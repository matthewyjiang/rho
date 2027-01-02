//! One child, one waiter. Dropping a connection never drops the supervisor.

use std::{
    fs::{self, DirBuilder},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use rho_atomic_file::{StagedAccess, StagedFile, WriteDurability};
use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    process::Command,
    sync::Notify,
    time::{sleep_until, timeout, Instant},
};
use uuid::Uuid;

use super::{
    manager::{snapshot, spawn_owned},
    record::{Record, SharedRecord},
    KeepWarm, ProcessLimits, ProcessRole, State, STOP_GRACE,
};

#[cfg(any(test, feature = "test-support"))]
#[path = "helper_fixture.rs"]
pub mod fixture;

#[cfg(test)]
#[path = "helper_tests.rs"]
mod tests;

const VERSION: u8 = 1;
const STOP: u8 = 1;
const ACK: u8 = 2;
const STOP_NOW: u8 = 3;

#[path = "helper_image.rs"]
pub mod image;

#[path = "helper_client.rs"]
mod client;
pub use client::stop_unbound;
#[path = "helper_receipts.rs"]
mod receipts;
pub(super) use client::Binding;
pub use receipts::Inventory;

/// Only sent once, on an inherited socket. The helper runs in the Rho home.
#[derive(Serialize, Deserialize)]
struct Start {
    session: String,
    id: String,
    service: bool,
    #[serde(default)]
    label: String,
    #[serde(default)]
    title: Option<String>,
    cwd: Vec<u8>,
    program: Vec<u8>,
    argv0: Vec<u8>,
    args: Vec<String>,
    env: Vec<(Vec<u8>, Vec<u8>)>,
    timeout: Option<Duration>,
    max_bytes: usize,
}

/// Private entry point before normal CLI and runtime setup.
pub fn process_helper(runs_for: fn(&Path) -> bool) -> std::process::ExitCode {
    leave_daemon();
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .and_then(|runtime| runtime.block_on(start(runs_for)));
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => std::process::ExitCode::FAILURE,
    }
}

/// Leaves the daemon's session, so nothing sent to that ends the command, and
/// closes what the daemon had open. Call before anything here opens a file.
fn leave_daemon() {
    // SAFETY: neither call takes a pointer, and only the standard descriptors
    // have an owner in this process yet.
    unsafe {
        libc::setsid();
        // Before Linux 5.9, or under a filter, only what the daemon opened
        // close-on-exec is closed, which is all that Rust opens.
        #[cfg(target_os = "linux")]
        libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32);
    }
}

async fn start(runs_for: fn(&Path) -> bool) -> io::Result<()> {
    use std::{
        ffi::OsString,
        os::{
            fd::AsFd,
            unix::{ffi::OsStringExt, process::CommandExt},
        },
        process::Stdio,
    };
    let socket = std::os::unix::net::UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    socket.set_nonblocking(true)?;
    let mut initial = UnixStream::from_std(socket)?;
    if !rho_local_ipc::peer_is_owner(&initial, rho_local_ipc::current_uid()) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // Allow another grace interval for the daemon to move us into a scope.
    let spec: Start = timeout(STOP_GRACE * 2, async {
        if initial.read_u8().await? != VERSION {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let len = initial.read_u32().await?;
        let mut bytes = Vec::new();
        (&mut initial)
            .take(u64::from(len))
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() != len as usize {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok::<_, io::Error>(serde_json::from_slice(&bytes)?)
    })
    .await??;
    let id = Uuid::parse_str(&spec.id).map_err(io::Error::other)?;
    let mut command = Command::new(OsString::from_vec(spec.program));
    command.as_std_mut().arg0(OsString::from_vec(spec.argv0));
    command
        .args(spec.args)
        .env_clear()
        .envs(
            spec.env
                .into_iter()
                .map(|(k, v)| (OsString::from_vec(k), OsString::from_vec(v))),
        )
        .current_dir(OsString::from_vec(spec.cwd))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    rho_tools::process_session::start_in_own_session(command.as_std_mut());
    let limits = ProcessLimits {
        max_bytes: spec.max_bytes,
        ..ProcessLimits::default()
    };
    let owner = Owner::bind(
        Path::new("."),
        spec.session,
        id,
        spec.service,
        spec.label,
        spec.title,
    )?;
    owner
        .run(command, spec.timeout, limits, initial, runs_for)
        .await
}

#[derive(Serialize, Deserialize)]
pub struct Receipt {
    session: String,
    pub id: String,
    /// Only the display command, never the prepared argv or environment.
    #[serde(default = "legacy_command")]
    command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    service: bool,
    started: SystemTime,
    end: Option<End>,
}

#[derive(Serialize, Deserialize)]
struct End {
    state: State,
    code: Option<i32>,
    signal: Option<i32>,
    at: SystemTime,
    expired: bool,
}

fn legacy_command() -> String {
    "background process".into()
}

struct Owner {
    receipt: Receipt,
    path: PathBuf,
    socket: PathBuf,
    listener: UnixListener,
    uid: u32,
    home: (u64, u64),
}

impl Owner {
    fn bind(
        home: &Path,
        session: String,
        id: Uuid,
        service: bool,
        command: String,
        title: Option<String>,
    ) -> io::Result<Self> {
        let metadata = home.metadata()?;
        let dir = rho_other_agents::paths::state_path(home, "process-v1");
        if let Err(error) = DirBuilder::new().mode(0o700).create(&dir) {
            if error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error);
            }
        }
        let private = dir.symlink_metadata()?;
        let uid = rho_local_ipc::current_uid();
        if !private.is_dir() || private.mode() & 0o077 != 0 || private.uid() != uid {
            return Err(io::Error::other("process directory is not private"));
        }
        let socket = dir.join(id.simple().to_string());
        let listener = UnixListener::bind(&socket)?;
        let owner = Self {
            path: socket.with_extension("json"),
            socket,
            listener,
            uid,
            home: (metadata.dev(), metadata.ino()),
            receipt: Receipt {
                session,
                id: id.to_string(),
                command,
                title,
                service,
                started: SystemTime::now(),
                end: None,
            },
        };
        owner.stage()?.create(&owner.path)?;
        Ok(owner)
    }

    fn stage(&self) -> io::Result<StagedFile> {
        StagedFile::beside(
            &self.path,
            &serde_json::to_vec(&self.receipt)?,
            StagedAccess::Private,
            WriteDurability::Durable,
        )
    }

    async fn accept(
        listener: &UnixListener,
        uid: u32,
        hello: &[u8],
    ) -> io::Result<(UnixStream, u64)> {
        let (mut stream, _) = listener.accept().await?;
        if !rho_local_ipc::peer_is_owner(&stream, uid) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut input = vec![0; hello.len()];
        let cursor = timeout(STOP_GRACE, async {
            stream.read_exact(&mut input).await?;
            if input != hello {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            stream.read_u64().await
        })
        .await??;
        Ok((stream, cursor))
    }

    async fn run(
        mut self,
        command: Command,
        deadline: Option<Duration>,
        limits: ProcessLimits,
        initial: UnixStream,
        runs_for: fn(&Path) -> bool,
    ) -> io::Result<()> {
        let role = if self.receipt.service {
            ProcessRole::Service
        } else {
            ProcessRole::Task {
                keep_warm: KeepWarm::Off,
            }
        };
        let record = Arc::new(Mutex::new(Record::new(
            self.receipt.id.clone(),
            self.receipt.command.clone(),
            role,
        )));
        let retention = limits.retention;
        let exited = Arc::new(Notify::new());
        spawn_owned(
            command,
            &record,
            deadline,
            limits,
            &exited,
            super::supervisor::Drain::Bounded,
        );
        // The sandbox can disappear with no daemon left to stop its helpers.
        #[cfg(debug_assertions)]
        rho_host_process::test_owner::stop_when_gone({
            let record = record.clone();
            move || {
                stop(&record, Duration::ZERO);
                tokio::spawn(async move {
                    super::manager::ended(&record).await;
                    std::process::exit(0);
                });
            }
        });
        let hello =
            serde_json::to_vec(&(VERSION, self.home, &self.receipt.session, &self.receipt.id))?;
        // An exit may arrive halfway through a reconnect. Keep that stream.
        let accept = || Self::accept(&self.listener, self.uid, &hello);
        let incoming = accept();
        tokio::pin!(incoming);
        let mut retry = None;
        let mut client = Some(Box::pin(serve(initial, 0, &record)));
        let mut offline = None;
        let mut expired = false;
        let mut finished = None;
        loop {
            let notified = exited.notified();
            if finished.is_none() {
                let r = record.lock().unwrap();
                if !r.state.is_live() {
                    self.receipt.end = Some(End {
                        state: r.state,
                        code: r.exit_code,
                        signal: r.signal,
                        at: SystemTime::now(),
                        expired: expired && r.state == State::Terminated,
                    });
                    drop(r);
                    retry = Some(Instant::now());
                    finished = Some(Instant::now() + retention);
                }
            }
            if retry.is_some_and(|at| at <= Instant::now()) {
                retry = match self.stage().and_then(|file| file.replace(&self.path)) {
                    Ok(()) => None,
                    Err(_) => {
                        record.lock().unwrap().detail =
                            Some("could not save process exit; retrying".into());
                        Some(Instant::now() + STOP_GRACE)
                    }
                };
            }
            tokio::select! {
                biased;
                () = notified, if finished.is_none() => continue,
                () = async { sleep_until(retry.unwrap()).await }, if retry.is_some() => continue,
                () = async { sleep_until(finished.or(offline).unwrap()).await },
                    if finished.is_some() || offline.is_some() => {
                    if finished.is_some() {
                        return Ok(());
                    }
                    // It may never open the session, and is there all the same.
                    let home = self.path.parent().and_then(rho_other_agents::paths::home_of);
                    if home.is_some_and(runs_for) {
                        offline = Some(Instant::now() + retention);
                        continue;
                    }
                    expired = true;
                    offline = None;
                    stop(&record, Duration::ZERO);
                }
                result = async { client.as_mut().unwrap().await }, if client.is_some() => {
                    if matches!(result, Ok(ACK)) && finished.is_some() && retry.is_none() {
                        return Ok(());
                    }
                    client = None;
                    offline = Some(Instant::now() + retention);
                }
                accepted = &mut incoming, if client.is_none() => {
                    incoming.set(accept());
                    if let Ok((stream, cursor)) = accepted {
                        offline = None;
                        client = Some(Box::pin(serve(stream, cursor, &record)));
                    }
                }
            }
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
    }
}

fn stop(record: &SharedRecord, grace: Duration) {
    if let Some(stop) = &record.lock().unwrap().stop {
        let _ = stop.send(grace);
    }
}

async fn serve(stream: UnixStream, mut cursor: u64, record: &SharedRecord) -> io::Result<u8> {
    // Dropping the write half shuts down the socket, including inherited stdin.
    let (mut read, mut write) = stream.into_split();
    let notify = record.lock().unwrap().notify.clone();
    let follow = async {
        loop {
            let changed = notify.notified();
            let view = snapshot(record, cursor);
            cursor = view.next_cursor;
            let bytes = serde_json::to_vec(&view)?;
            write.write_u64(bytes.len() as u64).await?;
            write.write_all(&bytes).await?;
            if !view.state.is_live() {
                return Ok::<_, io::Error>(());
            }
            changed.await;
        }
    };
    tokio::pin!(follow);
    let mut sent = false;
    loop {
        tokio::select! {
            result = &mut follow, if !sent => { result?; sent = true; }
            message = read.read_u8() => match message? {
                STOP => stop(record, STOP_GRACE),
                STOP_NOW => stop(record, Duration::ZERO),
                ACK if sent => return Ok(ACK),
                _ => return Err(io::ErrorKind::InvalidData.into()),
            },
        }
    }
}
