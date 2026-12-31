//! One PTY per kept shell. Only its current attachment can read or write it.
//! The stream pulls from the tail, never holding up the PTY on a slow link.
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rho_protocol::{
    Caller, ConnectionId, ErrorCode, HostPath, HostShellAttachParams, HostShellListResponse,
    HostShellOpenResponse, HostStreamEnd, HostStreamId, KeptShell, ListedShell, RpcError,
};
use rho_sdk::CancellationToken;
use tokio::{
    sync::{Notify, Semaphore},
    time::{timeout, Instant},
};
use uuid::Uuid;

use crate::app::daemon_http::tokens::DaemonTokenSet;

use super::{
    super::{
        device_credential::Device,
        machine::{failed, Machine},
    },
    terminal::Output,
    Ending, Handle, Spawn,
};

const LIMIT: usize = 10;
const BYTES: usize = 2 << 20;
const LIFETIME: Duration = Duration::from_hours(7 * 24);

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Machine {
    pub(super) async fn device(&self, caller: &Caller) -> Result<Arc<Device>, RpcError> {
        if let (Some(name), Some(generation)) = (caller.bridge_device(), caller.bridge_generation())
        {
            let device = Arc::new(Device {
                home: self.rho_home.clone(),
                name: name.to_owned(),
                generation: generation.to_owned(),
            });
            if self.shells().kept.current(device.clone()).await {
                return Ok(device);
            }
        }
        Err(RpcError::new(
            ErrorCode::InvalidParams,
            "keeping a shell requires a current paired device; reconnect or open an ordinary shell",
        ))
    }
}

#[derive(Default)]
struct Tail {
    modes: super::modes::Modes,
    bytes: VecDeque<u8>,
    next: u64,
    end: Option<HostStreamEnd>,
}

impl Tail {
    fn first(&self) -> u64 {
        self.next - self.bytes.len() as u64
    }
    fn append(&mut self, bytes: &[u8]) {
        let discard = (self.bytes.len() + bytes.len()).saturating_sub(BYTES);
        let (first, second) = self.bytes.as_slices();
        let left = discard.min(first.len());
        self.modes.advance(&first[..left]);
        self.modes.advance(&second[..discard - left]);
        self.bytes.drain(..discard);
        self.bytes.extend(bytes);
        self.next += bytes.len() as u64;
    }

    fn read(&self, offset: u64, most: usize) -> Option<(u64, Vec<u8>, Option<HostStreamEnd>)> {
        let at = offset.max(self.first());
        let start = usize::try_from(at - self.first()).ok()?;
        let stop = self.bytes.len().min(start + most);
        let end = if stop == self.bytes.len() {
            self.end.clone()
        } else {
            None
        };
        if start == stop && end.is_none() {
            return None;
        }
        Some((at, self.bytes.range(start..stop).copied().collect(), end))
    }
}

#[derive(Default)]
pub(super) struct History {
    tail: Mutex<Tail>,
    changed: Arc<Notify>,
    pub(super) stop: CancellationToken,
}

impl History {
    fn lock(&self) -> MutexGuard<'_, Tail> {
        self.tail.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn append(&self, bytes: &[u8]) {
        self.lock().append(bytes);
        self.changed.notify_waiters();
    }
}

struct Attachment {
    disconnected: CancellationToken,
    caller: Caller,
    stream: HostStreamId,
}

impl Attachment {
    fn matches(&self, connection: ConnectionId, stream: &HostStreamId) -> bool {
        self.caller.connection == connection && self.stream == *stream
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        self.caller.close_stream(&self.stream);
    }
}

struct Shell {
    id: String,
    device: Arc<Device>,
    cwd: HostPath,
    opened_at: u64,
    columns: u16,
    rows: u16,
    history: Arc<History>,
    handle: Option<Handle>,
    attached: Option<Attachment>,
    expires: Option<Instant>,
    ended: Option<Instant>,
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.history.stop.cancel();
    }
}

impl Shell {
    fn window(&self, offset: Option<u64>) -> KeptShell {
        let tail = self.history.lock();
        let (columns, rows) = self
            .handle
            .as_ref()
            .map_or((self.columns, self.rows), Handle::requested);
        let mut window = KeptShell::new(self.id.clone(), tail.first(), tail.next, columns, rows);
        window.modes = offset
            .filter(|&at| at < window.first)
            .map(|_| tail.modes.enabled());
        window
    }

    fn detach(&mut self) {
        self.attached = None;
        self.expires
            .get_or_insert_with(|| Instant::now() + LIFETIME);
    }

    fn expired(&self) -> bool {
        self.expires
            .is_some_and(|deadline| Instant::now() >= deadline)
    }
    fn owns(&self, connection: ConnectionId, stream: &HostStreamId) -> bool {
        self.attached
            .as_ref()
            .is_some_and(|active| active.matches(connection, stream))
    }

    fn install(
        &mut self,
        registry: &Registry,
        caller: Caller,
        offset: u64,
    ) -> Result<HostShellOpenResponse, RpcError> {
        let window = self.window(Some(offset));
        if offset > window.next {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "requested byte {offset} past the shell's next byte {}",
                    window.next
                ),
            ));
        }
        let history = Arc::downgrade(&self.history);
        let (stream, closed) = caller.open_replay_stream(
            offset.max(window.first),
            self.history.changed.clone(),
            move |at, most| history.upgrade()?.lock().read(at, most),
        )?;
        let connection = caller.connection;
        let mut response = HostShellOpenResponse::new(stream.clone());
        response.kept = Some(window);
        let disconnected = CancellationToken::new();
        self.attached = Some(Attachment {
            disconnected: disconnected.clone(),
            caller,
            stream: stream.clone(),
        });
        if self.ended.is_none() {
            self.expires = None;
        }
        tracing::info!(target: "rho_coding_agent::app::daemon_host::machine_shell::kept", id=%self.id,?connection,"kept shell attached");
        let registry = registry.clone();
        tokio::spawn(async move {
            let read_end = closed.await;
            disconnected.cancel();
            let mut shells = registry.lock();
            let Some(index) = shells
                .iter()
                .position(|shell| shell.owns(connection, &stream))
            else {
                return;
            };
            if read_end {
                shells.remove(index);
                return;
            }
            let shell = &mut shells[index];
            shell.detach();
            tracing::info!(target: "rho_coding_agent::app::daemon_host::machine_shell::kept", id=%shell.id,?connection,"kept shell detached");
        });
        Ok(response)
    }
}

#[derive(Clone)]
pub(in crate::app::daemon_host) struct Registry {
    shells: Arc<Mutex<Vec<Shell>>>,
    slots: Arc<Semaphore>,
    stopping: CancellationToken,
    checking: Arc<tokio::sync::Mutex<()>>,
    watching: Arc<std::sync::Once>,
}
impl Default for Registry {
    fn default() -> Self {
        Self {
            shells: Arc::default(),
            slots: Arc::new(Semaphore::new(LIMIT)),
            stopping: CancellationToken::new(),
            checking: Arc::default(),
            watching: Arc::new(std::sync::Once::new()),
        }
    }
}
impl Registry {
    fn lock(&self) -> MutexGuard<'_, Vec<Shell>> {
        self.shells.lock().unwrap_or_else(|e| e.into_inner())
    }

    // The blocking call retains the guard even on timeout. A stalled keychain
    // cannot pile up new reads. Each sweep checks every owner in one load.
    async fn current(&self, device: Arc<Device>) -> bool {
        Self::credentials(&self.checking, device.clone())
            .await
            .is_some_and(|tokens| device.current(&tokens))
    }
    async fn credentials(
        checking: &Arc<tokio::sync::Mutex<()>>,
        device: Arc<Device>,
    ) -> Option<DaemonTokenSet> {
        timeout(Duration::from_secs(2), async {
            let guard = checking.clone().lock_owned().await;
            let owner = device.clone();
            tokio::task::spawn_blocking(move || {
                let _guard = guard;
                owner.load()
            })
            .await
            .ok()
            .flatten()
        })
        .await
        .ok()
        .flatten()
    }

    pub(super) async fn open(
        &self,
        device: Arc<Device>,
        caller: Caller,
        cwd: HostPath,
        spawn: Spawn,
    ) -> Result<HostShellOpenResponse, RpcError> {
        let slot = self.slots.clone().try_acquire_owned().map_err(|_| {
            failed(format!(
                "kept shell limit: {LIMIT} running or stopping, asked for {}; end a shell first",
                LIMIT + 1
            ))
        })?;
        // A cancelled request must not strand a process between spawn and registration.
        let registry = self.clone();
        tokio::spawn(async move { registry.start(device, caller, cwd, spawn, slot).await })
            .await
            .map_err(|_| failed("kept shell startup interrupted"))?
    }

    async fn start(
        self,
        device: Arc<Device>,
        caller: Caller,
        cwd: HostPath,
        spawn: Spawn,
        slot: tokio::sync::OwnedSemaphorePermit,
    ) -> Result<HostShellOpenResponse, RpcError> {
        let columns = spawn.columns;
        let rows = spawn.rows;

        let history = Arc::new(History::default());
        let id = Uuid::new_v4().to_string();
        let mut shell = Shell {
            id: id.clone(),
            device: device.clone(),
            cwd,
            opened_at: now(),
            columns,
            rows,
            history: history.clone(),
            handle: None,
            attached: None,
            expires: None,
            ended: None,
        };
        let response = shell.install(&self, caller, 0)?;
        let stopping = self.stopping.clone();
        let requested = Instant::now();
        let (terminal, handle) = super::blocking(move || {
            anyhow::ensure!(
                !stopping.is_cancelled() && requested.elapsed() < Duration::from_secs(2),
                "daemon stopping or shell launch queued over 2 seconds"
            );
            super::Terminal::start(spawn)
        })
        .await?
        .map_err(|error| failed(format!("the kept shell did not start: {error:#}")))?;
        let authorized = self.current(device.clone()).await;
        shell.handle = Some(handle);
        let task = self.clone();
        let mut shells = self.lock();
        tokio::spawn(async move {
            let ending = terminal.run_to(&mut Output::Kept(&history)).await;
            tracing::info!(target: "rho_coding_agent::app::daemon_host::machine_shell::kept", %id,"kept shell ended");
            let mut shells = task.lock();
            if let Some(shell) = shells.iter_mut().find(|shell| shell.id == id) {
                if let Some(handle) = shell.handle.take() {
                    (shell.columns, shell.rows) = handle.requested();
                }
                shell.ended = Some(Instant::now());
                shell
                    .expires
                    .get_or_insert_with(|| Instant::now() + LIFETIME);
                history.lock().end = Some(match ending {
                    Ending::Exited(code) => HostStreamEnd::exited(code),
                    Ending::Signaled(signal) => HostStreamEnd::signaled(signal),
                    Ending::Failed(why) => HostStreamEnd::failed(why),
                    Ending::Closed => HostStreamEnd::Closed,
                });
                history.changed.notify_waiters();
            }
            drop(slot);
        });
        if !authorized {
            return Err(failed("opening device is no longer current"));
        }
        if self.stopping.is_cancelled() {
            return Err(failed("daemon stopping"));
        }

        // A disconnect while starting may have already run the stream's
        // close task before this shell entered the table.
        if shell
            .attached
            .as_ref()
            .is_some_and(|a| a.disconnected.is_cancelled())
        {
            shell.detach();
        }
        if shells.len() == LIMIT {
            let oldest = shells
                .iter()
                .enumerate()
                .filter_map(|(i, s)| Some((s.ended?, i)))
                .min()
                .expect("the running shell has a slot");
            shells.remove(oldest.1);
        }
        let id = shell.id.clone();
        tracing::info!(target: "rho_coding_agent::app::daemon_host::machine_shell::kept", %id,device=%device.name,"kept shell opened");
        shells.push(shell);
        drop(shells);
        self.watching.call_once(|| {
            let registry = self.clone();
            tokio::spawn(async move {
                // Interactive checks queued behind one another must not spend
                // the revocation budget or kill another device's shells.
                let sweep = Arc::new(tokio::sync::Mutex::new(()));
                let mut tick = tokio::time::interval(Duration::from_secs(4));
                loop {
                    tokio::select! {()=registry.stopping.cancelled()=>return,_=tick.tick()=>{}}
                    let owners: Vec<_> = registry.lock().iter().map(|s| s.device.clone()).collect();
                    let Some(first) = owners.first().cloned() else {
                        continue;
                    };
                    let set = Self::credentials(&sweep, first).await;
                    registry.sweep(&owners, set.as_ref());
                }
            });
        });
        Ok(response)
    }

    fn sweep(&self, owners: &[Arc<Device>], set: Option<&DaemonTokenSet>) {
        self.lock().retain_mut(|shell| {
            if shell.expired() {
                return false;
            }
            if !owners.contains(&shell.device) {
                return true;
            }
            if let Some(tokens) = set {
                return shell.device.current(tokens);
            }
            // The bridge can still have its backend open when its record
            // disappears. Close the stream, not the PTY, until verified.
            shell.detach();
            true
        });
    }

    pub(super) fn attach(
        &self,
        device: Arc<Device>,
        caller: Caller,
        params: HostShellAttachParams,
    ) -> Result<HostShellOpenResponse, RpcError> {
        self.lock()
            .iter_mut()
            .find(|s| s.id == params.id && s.device == device && !s.expired())
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "no such kept shell; list this device's shells or open a new one",
                )
            })?
            .install(self, caller, params.offset)
    }

    pub(super) fn list(&self, device: &Arc<Device>) -> HostShellListResponse {
        let shells = self
            .lock()
            .iter()
            .filter(|s| &s.device == device && !s.expired())
            .map(|s| {
                let mut shell = ListedShell::new(
                    s.window(None),
                    s.cwd.clone(),
                    s.opened_at,
                    s.attached.is_some(),
                );
                shell.expires_at = s.expires.map(|deadline| {
                    now() + deadline.saturating_duration_since(Instant::now()).as_secs()
                });
                shell.end = s.history.lock().end.clone();
                (s.handle.clone(), shell)
            })
            .collect::<Vec<_>>();
        let shells = shells
            .into_iter()
            .map(|(handle, mut shell)| {
                shell.program = handle.and_then(|h| h.foreground());
                shell
            })
            .collect();
        HostShellListResponse::new(shells)
    }

    pub(super) fn end(&self, device: &Arc<Device>, id: &str) {
        self.lock().retain(|s| s.id != id || &s.device != device);
    }

    pub(super) fn with_handle<T>(
        &self,
        connection: ConnectionId,
        stream: &HostStreamId,
        apply: impl FnOnce(&Handle) -> T,
    ) -> Option<Option<T>> {
        self.lock()
            .iter()
            .find(|s| s.owns(connection, stream))
            .map(|s| s.handle.as_ref().map(apply))
    }

    pub(super) fn upgrade_blockers(&self) -> usize {
        let handles = self
            .lock()
            .iter()
            .filter_map(|shell| shell.handle.clone())
            .collect::<Vec<_>>();
        handles
            .iter()
            .filter(|handle| handle.blocks_upgrade())
            .count()
    }

    pub(in crate::app::daemon_host) async fn stop(&self) {
        self.stopping.cancel();
        self.lock().clear();
        let _ = timeout(
            Duration::from_secs(2),
            self.slots.acquire_many(LIMIT as u32),
        )
        .await;
    }
}

#[cfg(test)]
#[path = "kept_tests.rs"]
mod tests;
