//! Daemon end of the private v1 socket. The manager mirrors the owner's retained
//! window, never the child handle. Closing the binding disconnects all readers.
use super::{
    receipts::Directory, snapshot, KeepWarm, ProcessRole, Receipt, Record, SharedRecord, Start,
    State, ACK, STOP, STOP_GRACE, STOP_NOW, VERSION,
};
use crate::{
    blocking::DiskCalls,
    tools::process::{manager::ended, record::RetainedChunk, Snapshot},
};
use rho_sdk::{ProcessEnvironment, ProcessExecution, ProcessInvocation, SessionId};
use std::{
    collections::HashMap,
    fs, io,
    os::{
        fd::OwnedFd,
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt},
            process::CommandExt,
        },
    },
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    process::Command,
    runtime::Handle,
    sync::{mpsc, watch, Notify},
    time::timeout,
};

pub(crate) struct Binding {
    pub(crate) home: PathBuf,
    pub(crate) session: SessionId,
    connected: watch::Sender<()>,
}

impl Binding {
    pub(crate) fn new(home: &Path, session: &SessionId) -> Self {
        Self {
            home: home.into(),
            session: session.clone(),
            connected: watch::channel(()).0,
        }
    }

    pub(crate) async fn recover(
        &self,
        receipts: Vec<Receipt>,
        consumed: &[String],
        exited: Arc<Notify>,
    ) -> io::Result<Vec<SharedRecord>> {
        let mut records = Vec::new();
        let mut acquire = Vec::new();
        for receipt in receipts {
            if receipt.session != self.session.as_str() {
                continue;
            }
            let role = if receipt.service {
                ProcessRole::Service
            } else {
                ProcessRole::Task {
                    keep_warm: KeepWarm::Off,
                }
            };
            let mut record = Record::new(receipt.id.clone(), "background process".into(), role);
            record.title = receipt.title;
            record.started = instant(receipt.started);
            // The conversation committed before history or receipt cleanup.
            // Restore the verdict without offering it to the agent again.
            if consumed.contains(&receipt.id) {
                record.observed = true;
                record.told = true;
            }
            let record = Arc::new(Mutex::new(record));
            let mut client = self.client(record.clone(), exited.clone());
            acquire.push(async move {
                let initial = client.connect().await;
                client.begin(initial).await;
            });
            records.push(record);
        }
        futures_util::future::join_all(acquire).await;
        Ok(records)
    }

    pub(crate) fn client(&self, record: SharedRecord, exited: Arc<Notify>) -> Client {
        let (tx, stop) = mpsc::unbounded_channel();
        let id = {
            let mut r = record.lock().unwrap();
            r.helper = true;
            r.stop = Some(tx);
            r.id.clone()
        };
        Client {
            home: self.home.clone(),
            session: self.session.clone(),
            id,
            record,
            exited,
            detached: self.connected.subscribe(),
            stop,
            intent: None,
            reaper: None,
            missing: false,
        }
    }
}

impl Client {
    pub(crate) async fn launch(
        self,
        cmd: Command,
        execution: ProcessExecution,
        max_bytes: usize,
        image: super::image::Image,
    ) -> Result<Snapshot, String> {
        let record = self.record.clone();
        let mut client = self;
        // Cancellation of a tool call must not strand a registered Starting record.
        tokio::spawn(async move {
            let start = client.prepare(cmd.as_std(), &execution, max_bytes);
            let initial = client.bootstrap(start, image).await;
            match initial {
                Err(error) if client.reaper.is_none() => client.finish(
                    State::FailedToStart,
                    format!("could not start process helper: {error}"),
                ),
                // Once spawned, only reconnect. A lost reply doesn't mean the
                // command failed to start, even before its receipt appears.
                result => client.begin(result.map(Some)).await,
            }
            Ok(snapshot(&record, 0))
        })
        .await
        .map_err(|_| "process helper startup interrupted".to_string())?
    }
}

pub(crate) struct Client {
    home: PathBuf,
    session: SessionId,
    id: String,
    record: SharedRecord,
    exited: Arc<Notify>,
    detached: watch::Receiver<()>,
    stop: mpsc::UnboundedReceiver<Duration>,
    intent: Option<u8>,
    reaper: Option<tokio::task::JoinHandle<()>>,
    missing: bool,
}

impl Client {
    fn prepare(
        &self,
        cmd: &std::process::Command,
        execution: &ProcessExecution,
        max_bytes: usize,
    ) -> Start {
        let mut env: HashMap<_, _> = match execution.environment() {
            ProcessEnvironment::InheritAll | ProcessEnvironment::InheritExcept { .. } => {
                std::env::vars_os().collect()
            }
            _ => HashMap::new(), // env_clear: only the prepared entries are inherited.
        };
        for (key, value) in cmd.get_envs() {
            if let Some(value) = value {
                env.insert(key.to_owned(), value.to_owned());
            } else {
                env.remove(key);
            }
        }
        let argv0 = match execution.invocation() {
            ProcessInvocation::Shell { executable, .. }
            | ProcessInvocation::Executable { executable, .. } => executable.as_os_str(),
            _ => cmd.get_program(),
        };
        let record = self.record.lock().unwrap();
        Start {
            session: self.session.to_string(),
            id: self.id.clone(),
            label: record.command.clone(),
            title: record.title.clone(),
            service: !record.role.is_task(),
            cwd: execution
                .working_directory()
                .as_os_str()
                .as_bytes()
                .to_vec(),
            program: cmd.get_program().as_bytes().to_vec(),
            argv0: argv0.as_bytes().to_vec(),
            args: cmd
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect(),
            env: env
                .into_iter()
                .map(|(k, v)| (k.into_encoded_bytes(), v.into_encoded_bytes()))
                .collect(),
            timeout: execution.output_limits().timeout(),
            max_bytes,
        }
    }

    async fn bootstrap(
        &mut self,
        start: Start,
        image: super::image::Image,
    ) -> io::Result<(UnixStream, Snapshot)> {
        let bytes = serde_json::to_vec(&start)?;
        let len = u32::try_from(bytes.len()).map_err(io::Error::other)?;
        let (mut stream, child) = UnixStream::pair()?;
        let mut cmd = Command::from(helper_command(&image.path(), &self.home));
        cmd.stdin(OwnedFd::from(child.into_std()?));
        let mut child = cmd.spawn()?;
        drop(cmd);
        #[cfg(target_os = "linux")]
        isolate_process_helper(&self.home, child.id().unwrap()).await;
        self.reaper = Some(tokio::spawn(async move {
            let _ = child.wait().await;
        }));
        timeout(STOP_GRACE, async {
            stream.write_u8(VERSION).await?;
            stream.write_u32(len).await?;
            stream.write_all(&bytes).await?;
            let first = frame(&mut stream, &self.id).await?;
            Ok((stream, first))
        })
        .await?
    }

    async fn receipt(&self) -> io::Result<Receipt> {
        let (home, session, id) = (self.home.clone(), self.session.clone(), self.id.clone());
        on_disk(move || {
            let receipt = Directory::open(&home)?.read(&id)?;
            if receipt.session != session.as_str() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            Ok(receipt)
        })
        .await
    }

    async fn connect(&mut self) -> io::Result<Option<(UnixStream, Snapshot)>> {
        // No receipt can still be arriving once our helper has been reaped.
        if self
            .reaper
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
            && self
                .receipt()
                .await
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        {
            self.finish(
                State::FailedToStart,
                "process helper exited before publishing ownership".into(),
            );
            return Ok(None);
        }
        let (home, id) = (self.home.clone(), self.id.clone());
        let open = on_disk(move || {
            let dir = Directory::open(&home)?;
            let socket = dir.socket(&id)?;
            let meta = socket.symlink_metadata()?;
            if !meta.file_type().is_socket() || meta.uid() != rho_local_ipc::current_uid() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            #[cfg(not(target_os = "linux"))]
            if std::os::unix::net::SocketAddr::from_pathname(&socket).is_err() {
                // The helper bound relative to its home. Only the client needs
                // a short name, and only until connect returns.
                use std::os::unix::fs::{symlink, PermissionsExt};
                let short = tempfile::Builder::new()
                    .permissions(fs::Permissions::from_mode(0o700))
                    .tempdir_in("/tmp")?;
                let alias = short.path().join("owner");
                symlink(&socket, &alias)?;
                let stream = Handle::current().block_on(UnixStream::connect(alias))?;
                return Ok((stream, fs::metadata(&home)?));
            }
            // Looks the path up on disk too.
            let stream = Handle::current().block_on(UnixStream::connect(socket))?;
            Ok((stream, fs::metadata(&home)?))
        });
        let (mut stream, meta) = match timeout(STOP_GRACE, open).await? {
            Ok(opened) => {
                self.missing = false;
                opened
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                // A clean owner publishes its exit before removing the socket.
                let receipt = self.receipt().await?;
                if let Some(end) = receipt.end {
                    self.apply_end(&end);
                    self.finish(end.state, "process output unavailable after restart".into());
                } else if !std::mem::replace(&mut self.missing, true)
                    || self.reaper.as_ref().is_some_and(|task| !task.is_finished())
                {
                    // Recheck the socket and receipt before reporting a lost owner.
                    return Err(e);
                } else {
                    self.finish(
                        State::Exited,
                        "process owner lost; command may still run".into(),
                    );
                }
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        if !rho_local_ipc::peer_is_owner(&stream, rho_local_ipc::current_uid()) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let hello = serde_json::to_vec(&(
            VERSION,
            (meta.dev(), meta.ino()),
            self.session.as_str(),
            &self.id,
        ))?;
        let cursor = self.record.lock().unwrap().next;
        timeout(STOP_GRACE, async {
            stream.write_all(&hello).await?;
            stream.write_u64(cursor).await?;
            let first = frame(&mut stream, &self.id).await?;
            Ok(Some((stream, first)))
        })
        .await?
    }

    // Publish the first snapshot (or a waiting record) before bind returns.
    async fn begin(mut self, initial: io::Result<Option<(UnixStream, Snapshot)>>) {
        let mut current = self.accept(initial).await;
        let mut detached = self.detached.clone();
        tokio::spawn(async move {
            let follow = async {
                loop {
                    if let Ok(connection) = current {
                        let Some(stream) = connection else { return };
                        match self.follow_stream(stream).await {
                            Ok(()) => return,
                            Err(error) => self.unavailable(&error),
                        }
                    }
                    tokio::time::sleep(STOP_GRACE).await;
                    let next = self.connect().await;
                    current = self.accept(next).await;
                }
            };
            tokio::select! {
                biased;
                _ = detached.changed() => (),
                () = follow => (),
            }
        });
    }

    async fn accept(
        &self,
        result: io::Result<Option<(UnixStream, Snapshot)>>,
    ) -> io::Result<Option<UnixStream>> {
        match result {
            Ok(Some((stream, view))) => {
                self.apply(view).await;
                Ok(Some(stream))
            }
            Ok(None) => Ok(None),
            Err(error) => {
                self.unavailable(&error);
                Err(error)
            }
        }
    }

    async fn follow_stream(&mut self, mut stream: UnixStream) -> io::Result<()> {
        let (mut read, mut write) = stream.split();
        if let Some(intent) = self.intent {
            write.write_u8(intent).await?;
        }
        while self.record.lock().unwrap().state.is_live() {
            let next = frame(&mut read, &self.id);
            tokio::pin!(next);
            let view = loop {
                tokio::select! {
                    result = &mut next => break result?,
                    Some(grace) = self.stop.recv() => {
                        let op = if grace.is_zero() { STOP_NOW } else { STOP };
                        if self.intent.is_none() || self.intent == Some(STOP) && op == STOP_NOW {
                            self.intent = Some(op);
                            write.write_u8(op).await?;
                        }
                    }
                }
            };
            self.apply(view).await;
        }
        self.settled().await;
        let _ = write.write_u8(ACK).await;
        self.release();
        self.exited.notify_waiters();
        Ok(())
    }

    /// Resolves once nobody needs the helper's copy of the result: the saved
    /// conversation has it, or the session's shutdown ended the command.
    async fn settled(&self) {
        loop {
            let changed = {
                let record = self.record.lock().unwrap();
                if record.told || (self.intent.is_some() && !record.stop_asked) {
                    return;
                }
                record.notify.clone().notified_owned()
            };
            changed.await;
        }
    }

    async fn apply(&self, view: Snapshot) {
        if !view.state.is_live() {
            if let Ok(Receipt { end: Some(end), .. }) = self.receipt().await {
                self.apply_end(&end);
            }
        }
        self.show(view);
    }

    fn show(&self, view: Snapshot) {
        let live = view.state.is_live();
        let _delivery = crate::app::notification_delivery::lock();
        let mut r = self.record.lock().unwrap();
        if !view.command.is_empty() {
            r.command = view.command;
        }
        // The owner already enforced byte and chunk limits before UTF-8 decoding.
        while r
            .chunks
            .front()
            .is_some_and(|c| c.chunk.cursor < view.first_cursor)
        {
            r.chunks.pop_front();
        }
        if !view.chunks.is_empty() {
            r.last_output_at = Some(Instant::now());
        }
        r.chunks
            .extend(view.chunks.into_iter().map(|chunk| RetainedChunk {
                byte_cost: chunk.text.len(),
                chunk,
            }));
        r.next = view.next_cursor;
        r.state = view.state;
        r.exit_code = view.exit_code;
        r.detail = view.terminal_detail;
        if !live {
            r.completed = Some(Instant::now());
            r.stop = None;
        }
        r.notify.notify_waiters();
        drop(r);
        if !live {
            self.exited.notify_waiters();
        }
    }

    fn apply_end(&self, end: &super::End) {
        let mut r = self.record.lock().unwrap();
        r.signal = end.signal;
        r.exit_code = end.code;
        r.exited_at = Some(instant(end.at));
        if end.expired {
            r.note = Some("process stopped after 30 minutes without a daemon".into());
        }
    }

    fn unavailable(&self, error: &io::Error) {
        let mut record = self.record.lock().unwrap();
        record.detail = Some(format!(
            "process owner unavailable ({error}); reconnecting, do not restart"
        ));
        record.notify.notify_waiters();
    }

    fn release(&self) {
        let mut record = self.record.lock().unwrap();
        record.released = true;
        record.notify.notify_waiters();
    }

    fn finish(&self, state: State, detail: String) {
        let mut view = snapshot(&self.record, u64::MAX);
        view.state = state;
        view.next_cursor = view.available_cursor;
        view.terminal_detail = Some(detail);
        self.release();
        self.show(view);
    }
}

/// Starts `program`, a copy of this one, as [`super::process_helper`] in the
/// Rho home. Give it no `pre_exec` hook: std then forks, which stops the threads
/// of a large daemon until its page tables are copied. The helper does such
/// work itself.
pub(super) fn helper_command(program: &Path, home: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.arg0("rho-process-v1")
        .current_dir(home)
        .env_clear()
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(debug_assertions)]
    if let Some(lock) = std::env::var_os(rho_host_process::test_owner::VARIABLE) {
        cmd.env(rho_host_process::test_owner::VARIABLE, lock);
    }
    cmd
}

async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    static CALLS: DiskCalls = DiskCalls::few_at_once();
    CALLS.run(work).await.map_err(io::Error::other)?
}

/// Resolves once the helper of a result nobody waits for knows.
async fn released(record: &SharedRecord) {
    loop {
        let changed = {
            let record = record.lock().unwrap();
            if record.released || !record.told {
                return;
            }
            record.notify.clone().notified_owned()
        };
        changed.await;
    }
}

async fn frame(read: &mut (impl AsyncRead + Unpin), id: &str) -> io::Result<Snapshot> {
    let len = read.read_u64().await?;
    let mut bytes = Vec::new();
    read.take(len).read_to_end(&mut bytes).await?;
    let view: Snapshot = serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    if bytes.len() as u64 != len || view.process_id != id {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(view)
}

fn instant(time: SystemTime) -> Instant {
    let now = Instant::now();
    now.checked_sub(time.elapsed().unwrap_or_default())
        .unwrap_or(now)
}

/// Stops the commands of a session no one opens. The helpers of `unwanted`
/// ones, whose results nobody will read, let go of those too.
pub async fn stop_unbound(
    home: &Path,
    session: &SessionId,
    receipts: Vec<Receipt>,
    unwanted: &[String],
) -> io::Result<()> {
    let binding = Binding::new(home, session);
    let records = binding.recover(receipts, unwanted, Arc::default()).await?;
    for record in &records {
        if let Some(stop) = &record.lock().unwrap().stop {
            let _ = stop.send(Duration::ZERO);
        }
    }
    // One retry delay, a connect and handshake, then the bounded pipe drain.
    timeout(STOP_GRACE * 4, async {
        for record in records {
            ended(&record).await;
            released(&record).await;
        }
    })
    .await?;
    Ok(())
}

/// Move the still-unreaped helper before it starts the command. A failed
/// move leaves it in the daemon's unit, subject to that unit's KillMode.
#[cfg(target_os = "linux")]
async fn isolate_process_helper(home: &Path, pid: u32) {
    use rho_host_process::user_scope::{caller_slice, move_to_scope};

    let home = home.to_owned();
    let _ = tokio::task::spawn_blocking(move || {
        let Ok(cgroup) = std::fs::read_to_string("/proc/self/cgroup") else { return };
        let Some(slice) = caller_slice(&cgroup) else { return };
        let unit = format!("rho-process-{pid}.scope");
        if let Err(error) = move_to_scope(&unit, slice, pid, &home) {
            tracing::warn!(target: "rho_coding_agent::daemon::platform::unix::user_scope", %unit, %error, "could not move background process out of the daemon unit; restarting the unit may stop it");
        }
    }).await;
}
