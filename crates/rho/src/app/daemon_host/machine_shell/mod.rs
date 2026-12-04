//! The `rho/host/shell/*` host calls on the daemon's machine
//! (`docs/protocol.md`, "A shell on the daemon's machine"): a terminal's
//! shell for a person's frontend, as ssh would start one, which rho-ui ran
//! over ssh and through `rho-ui serve` before.
//!
//! This module answers the calls and keeps each connection's shells;
//! `terminal.rs` runs one under a pseudo-terminal. A shell's output stream
//! names it, and stream ids repeat across connections, so shells are kept
//! by connection and id. Each open and end is logged with who made it and
//! the folder, never what is typed or printed.

use std::{
    collections::{hash_map::Entry, HashMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard,
    },
};

use rho_protocol::{
    methods::{
        HostShellInputParams, HostShellInputResponse, HostShellOpenParams, HostShellOpenResponse,
        HostShellResizeParams, HostShellResizeResponse, HostStreamId, ShellInputLimit,
        HOST_SHELL_INPUT_MAX_BYTES, HOST_SHELL_OPEN,
    },
    Caller, ConnectionId, ErrorCode, RpcError, ShellService, StreamPacing,
};

use super::machine::{absolute, blocking, failed, log_call, Machine};

mod terminal;

use terminal::{Ending, Request, Spawn, Terminal};

impl ShellService for Machine {
    async fn open(
        &self,
        caller: Caller,
        params: HostShellOpenParams,
    ) -> Result<HostShellOpenResponse, RpcError> {
        let HostShellOpenParams {
            cwd,
            term,
            columns,
            rows,
            variables,
            ..
        } = params;
        log_call(&caller, HOST_SHELL_OPEN, [&cwd]);
        let folder = absolute(&cwd)?.to_path_buf();
        let mut environment: Vec<(String, String)> = self
            .login_environment()
            .await
            .iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let program = self.shell_program(&environment);
        environment.push(("TERM".to_owned(), term));
        environment.extend(
            variables
                .iter()
                .map(|(name, value)| (name.to_owned(), value.to_owned())),
        );
        // Opened first, so a connection at its limit starts no shell; the
        // call closes it if the shell does not start.
        let output = caller.open_stream_paced(StreamPacing::Interactive)?;
        let shell = output.id().clone();
        let queued = Arc::new(AtomicU64::new(0));
        let spawn = Spawn {
            program,
            folder,
            environment,
            columns: columns.get(),
            rows: rows.get(),
            queued: Arc::clone(&queued),
        };
        let terminal = blocking(move || Terminal::start(spawn))
            .await?
            .map_err(|error| failed(format!("the shell did not start in {cwd}: {error:#}")))?;
        let input = ShellInput {
            requests: terminal.requests(),
            queued,
        };
        self.shells.add(&caller, shell.clone(), input);
        let shells = self.shells.clone();
        let response = HostShellOpenResponse::new(shell.clone());
        tokio::spawn(async move {
            let ending = terminal.run(output).await;
            log_end(&caller, &shell, &ending);
            shells.ended(caller.connection, shell);
        });
        Ok(response)
    }

    fn input(
        &self,
        caller: &Caller,
        params: HostShellInputParams,
    ) -> Result<HostShellInputResponse, RpcError> {
        let bytes = params.bytes().map_err(|error| {
            RpcError::new(
                ErrorCode::InvalidParams,
                format!("`data` isn't base64: {error}"),
            )
        })?;
        if let Some(input) = self.shells.find(caller.connection, &params.shell)? {
            input.write(bytes)?;
        }
        Ok(HostShellInputResponse::default())
    }

    fn resize(
        &self,
        caller: &Caller,
        params: HostShellResizeParams,
    ) -> Result<HostShellResizeResponse, RpcError> {
        if let Some(input) = self.shells.find(caller.connection, &params.shell)? {
            input.send(Request::Resize {
                columns: params.columns.get(),
                rows: params.rows.get(),
            });
        }
        Ok(HostShellResizeResponse::default())
    }
}

impl Machine {
    /// The program a shell runs: on Unix the user's login shell, else the
    /// environment's `SHELL`, else `/bin/sh`; on Windows `%ComSpec%`, else
    /// `cmd.exe`, as a console starts.
    fn shell_program(&self, environment: &[(String, String)]) -> PathBuf {
        let named = |wanted: &str| {
            environment
                .iter()
                .find(|(name, value)| name.eq_ignore_ascii_case(wanted) && !value.is_empty())
                .map(|(_, value)| PathBuf::from(value))
        };
        if cfg!(windows) {
            named("ComSpec").unwrap_or_else(|| PathBuf::from("cmd.exe"))
        } else {
            self.login_shell()
                .or_else(|| named("SHELL"))
                .unwrap_or_else(|| PathBuf::from("/bin/sh"))
        }
    }
}

/// Where what is typed into one shell, and its resizes, go, and how many
/// typed bytes wait there that the shell has not read.
#[derive(Clone)]
struct ShellInput {
    requests: std::sync::mpsc::Sender<Request>,
    /// Bytes handed to the shell's writer that it has not written yet.
    queued: Arc<AtomicU64>,
}

impl ShellInput {
    /// Queues `bytes` for the shell, unless that would hold more than
    /// [`HOST_SHELL_INPUT_MAX_BYTES`] of its input unwritten.
    fn write(&self, bytes: Vec<u8>) -> Result<(), RpcError> {
        let asked = bytes.len() as u64;
        let limit = u64::from(HOST_SHELL_INPUT_MAX_BYTES);
        self.queued
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |queued| {
                (queued + asked <= limit).then_some(queued + asked)
            })
            .map_err(|queued| input_full(queued, asked))?;
        self.send(Request::Write(bytes));
        Ok(())
    }

    /// Hands `request` to the shell's writer, which, once the shell is
    /// gone, drops it: the shell took it and did nothing, as the protocol
    /// says of an ended shell.
    fn send(&self, request: Request) {
        if let Err(std::sync::mpsc::SendError(Request::Write(bytes))) = self.requests.send(request)
        {
            self.queued.fetch_sub(bytes.len() as u64, Ordering::AcqRel);
        }
    }
}

/// [`ErrorCode::ShellInputFull`] for an input of `asked` bytes to a shell
/// holding `queued` unwritten.
fn input_full(queued: u64, asked: u64) -> RpcError {
    RpcError::new(
        ErrorCode::ShellInputFull,
        format!(
            "the shell holds {queued} bytes of input it hasn't read, and {asked} more would pass the {HOST_SHELL_INPUT_MAX_BYTES}-byte limit (HOST_SHELL_INPUT_MAX_BYTES); send it again once the shell reads"
        ),
    )
    .with_data(
        serde_json::to_value(ShellInputLimit::new(HOST_SHELL_INPUT_MAX_BYTES, asked))
            .expect("a limit is JSON"),
    )
}

/// The shells of every connection.
#[derive(Clone, Default)]
pub(super) struct Shells(Arc<Mutex<HashMap<ConnectionId, ConnectionShells>>>);

/// One connection's shells.
#[derive(Default)]
struct ConnectionShells {
    running: HashMap<HostStreamId, ShellInput>,
    /// Shells that ended, whose input and resizes the protocol has them
    /// take and do nothing with until the connection closes.
    ended: HashSet<HostStreamId>,
}

impl Shells {
    fn lock(&self) -> MutexGuard<'_, HashMap<ConnectionId, ConnectionShells>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Keeps `input` as `shell` of `caller`'s connection, which forgets its
    /// shells once it closes.
    fn add(&self, caller: &Caller, shell: HostStreamId, input: ShellInput) {
        let mut shells = self.lock();
        let connection = match shells.entry(caller.connection) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let this = self.clone();
                let (connection, left) = (caller.connection, caller.left());
                tokio::spawn(async move {
                    left.await;
                    this.lock().remove(&connection);
                });
                entry.insert(ConnectionShells::default())
            }
        };
        connection.running.insert(shell, input);
    }

    /// Marks `shell` of `connection` ended.
    fn ended(&self, connection: ConnectionId, shell: HostStreamId) {
        if let Some(shells) = self.lock().get_mut(&connection) {
            shells.running.remove(&shell);
            shells.ended.insert(shell);
        }
    }

    /// The input of `connection`'s running `shell`: `None` for one that
    /// ended.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidParams`] for a stream of the connection that is
    /// no shell of it, such as a diff's.
    fn find(
        &self,
        connection: ConnectionId,
        shell: &HostStreamId,
    ) -> Result<Option<ShellInput>, RpcError> {
        let shells = self.lock();
        let shells = shells.get(&connection);
        if let Some(input) = shells.and_then(|shells| shells.running.get(shell)) {
            return Ok(Some(input.clone()));
        }
        if shells.is_some_and(|shells| shells.ended.contains(shell)) {
            return Ok(None);
        }
        Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!("host stream {shell} isn't a shell of this connection"),
        ))
    }
}

/// Logs how a shell ended, with who opened it; never what it printed.
fn log_end(caller: &Caller, shell: &HostStreamId, ending: &Ending) {
    tracing::info!(
        connection = ?caller.connection,
        client = ?caller.client.name,
        client_version = ?caller.client.version,
        %shell,
        ending = ?ending,
        "host shell ended"
    );
}

#[cfg(test)]
#[path = "machine_shell_tests.rs"]
mod tests;
