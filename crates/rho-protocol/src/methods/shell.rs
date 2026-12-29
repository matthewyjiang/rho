//! A person's frontend running a terminal on the daemon's machine through
//! the daemon, as it would through ssh: the user's shell under a
//! pseudo-terminal there ([`HOST_SHELL_OPEN`]), what is typed into it
//! ([`HOST_SHELL_INPUT`]), and its terminal's size ([`HOST_SHELL_RESIZE`]).
//! A daemon that serves them names [`super::DaemonFeature::HostShell`]; one
//! that also names the program in a shell's foreground
//! ([`HOST_SHELL_FOREGROUND`]) names
//! [`super::DaemonFeature::HostShellForeground`].
//!
//! A shell is named by the host stream of what it prints, which the client
//! reads as any other ([`super::HOST_STREAM_READ`]). That stream ends
//! [`super::HostStreamEnd::Exited`] or [`super::HostStreamEnd::Signaled`]
//! after the last of what the shell printed. Closing it
//! ([`super::HOST_STREAM_CLOSE`]), or the connection, hangs up on the
//! shell, unless kept: then it only detaches. Open shells count against
//! the connection's [`super::HOST_STREAM_LIMIT`] as any stream does.
//!
//! They are host calls ([`super::host`]): they need
//! [`super::ClientCapability::Answer`], and the daemon logs each open and
//! end with who made it and the folder, never what is typed or printed.

use std::{fmt, num::NonZeroU16};

use base64::Engine as _;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ClientEnvironment, HostPath, HostStreamId};

/// Start the user's shell under a pseudo-terminal on the daemon's machine.
pub const HOST_SHELL_OPEN: &str = "rho/host/shell/open";
pub const HOST_SHELL_ATTACH: &str = "rho/host/shell/attach";
pub const HOST_SHELL_END: &str = "rho/host/shell/end";
pub const HOST_SHELL_LIST: &str = "rho/host/shell/list";
/// Type into a shell.
pub const HOST_SHELL_INPUT: &str = "rho/host/shell/input";
/// Tell a shell its terminal's new size.
pub const HOST_SHELL_RESIZE: &str = "rho/host/shell/resize";
/// Name the program in the foreground of a shell's terminal.
pub const HOST_SHELL_FOREGROUND: &str = "rho/host/shell/foreground";

/// The most bytes of a shell's input the daemon holds that the shell has
/// not read; [`HOST_SHELL_INPUT`] past it gets
/// [`crate::ErrorCode::ShellInputFull`] and takes none of its bytes. One
/// input carries at most this, so any paste that fits one message is taken
/// while the shell reads.
//
// A pseudo-terminal holds 18 KiB a program has not read (Linux, canonical
// and raw mode), so a paste into a program that reads slowly, or a shell
// that is busy, waits in the daemon. This is as many bytes as one
// JSON-RPC message carries base64-encoded, about 12 MiB: one paste of any
// size a client can send, and a bound on what a shell that never reads
// holds of the daemon's memory.
pub const HOST_SHELL_INPUT_MAX_BYTES: u32 = super::HOST_STREAM_READ_MAX_BYTES;

/// Params of [`HOST_SHELL_OPEN`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostShellOpenParams {
    /// With `host_kept_shells`, keep the shell on disconnect.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep: bool,
    /// The folder the shell starts in, absolute.
    pub cwd: HostPath,
    /// The terminal type the shell is told (`TERM`), such as
    /// `xterm-256color`.
    pub term: String,
    pub columns: NonZeroU16,
    pub rows: NonZeroU16,
    /// Variables set over the login environment, such as `COLORTERM`,
    /// `TERM_PROGRAM` or the client's `LANG`, as ssh's `SendEnv` would.
    #[serde(default, skip_serializing_if = "ClientEnvironment::is_empty")]
    pub variables: ClientEnvironment,
}

impl HostShellOpenParams {
    /// A shell in `cwd`, on a `term` of `columns` by `rows`, with no
    /// variables of the client's.
    pub fn new(
        cwd: HostPath,
        term: impl Into<String>,
        columns: NonZeroU16,
        rows: NonZeroU16,
    ) -> Self {
        Self {
            cwd,
            term: term.into(),
            columns,
            rows,
            keep: false,
            variables: ClientEnvironment::default(),
        }
    }

    /// The same shell, with `variables` set over the login environment.
    pub fn with_variables(mut self, variables: ClientEnvironment) -> Self {
        self.variables = variables;
        self
    }
}

/// Result of [`HOST_SHELL_OPEN`]: the shell runs. Protocol minors may add
/// fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostShellOpenResponse {
    /// The stable identity and replay window of a kept shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<KeptShell>,
    /// The shell, by the stream of what it prints, which
    /// [`HOST_SHELL_INPUT`] and [`HOST_SHELL_RESIZE`] name.
    pub shell: HostStreamId,
}

impl HostShellOpenResponse {
    pub fn new(shell: HostStreamId) -> Self {
        Self { shell, kept: None }
    }
}

/// Params of [`HOST_SHELL_INPUT`]. Its `Debug` shows how many bytes it
/// carries, not which: they may be a password typed at a prompt.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostShellInputParams {
    pub shell: HostStreamId,
    /// The bytes, base64-encoded, as typed or as the terminal's replies to
    /// the program's queries.
    pub data: String,
}

impl HostShellInputParams {
    /// Types `bytes` into `shell`.
    pub fn new(shell: HostStreamId, bytes: &[u8]) -> Self {
        Self {
            shell,
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        }
    }

    /// The bytes [`Self::data`] encodes.
    ///
    /// # Errors
    ///
    /// When [`Self::data`] is not base64.
    pub fn bytes(&self) -> Result<Vec<u8>, base64::DecodeError> {
        base64::engine::general_purpose::STANDARD.decode(&self.data)
    }
}

impl fmt::Debug for HostShellInputParams {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HostShellInputParams")
            .field("shell", &self.shell)
            .field("data_len", &self.data.len())
            .finish_non_exhaustive()
    }
}

/// `data` of [`crate::ErrorCode::ShellInputFull`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ShellInputLimit {
    /// The most bytes of input the daemon holds unread for one shell,
    /// [`HOST_SHELL_INPUT_MAX_BYTES`].
    pub limit: u32,
    /// The bytes the refused input carried.
    pub asked: u64,
}

impl ShellInputLimit {
    pub fn new(limit: u32, asked: u64) -> Self {
        Self { limit, asked }
    }
}

/// Result of [`HOST_SHELL_INPUT`]: the daemon took the bytes, to write to
/// the shell in order with the other input and resizes of the connection.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostShellInputResponse {}

/// Params of [`HOST_SHELL_RESIZE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostShellResizeParams {
    pub shell: HostStreamId,
    pub columns: NonZeroU16,
    pub rows: NonZeroU16,
}

impl HostShellResizeParams {
    /// Tells `shell` its terminal is now `columns` by `rows`.
    pub fn new(shell: HostStreamId, columns: NonZeroU16, rows: NonZeroU16) -> Self {
        Self {
            shell,
            columns,
            rows,
        }
    }
}

/// Result of [`HOST_SHELL_RESIZE`]: the daemon took the size, in order
/// with the connection's input.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostShellResizeResponse {}

/// Params of [`HOST_SHELL_FOREGROUND`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostShellForegroundParams {
    pub shell: HostStreamId,
}

impl HostShellForegroundParams {
    /// Asks which program runs in the foreground of `shell`'s terminal.
    pub fn new(shell: HostStreamId) -> Self {
        Self { shell }
    }
}

/// Result of [`HOST_SHELL_FOREGROUND`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostShellForegroundResponse {
    /// The name of the program leading the foreground job of the shell's
    /// terminal (a pipeline's first), as the machine names its processes,
    /// such as `vim` or `sleep`, or the shell's own (`zsh`) at its prompt.
    /// Absent where the machine does not say: on Windows, whose consoles
    /// have no foreground job, once the shell ended, or while a job runs
    /// whose leader exited; a client keeps the name it had. Linux cuts a
    /// name to 15 bytes. The program chose it, so a client shows it as
    /// text, without control characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
}

impl HostShellForegroundResponse {
    /// Names `program`, if known.
    pub fn new(program: Option<String>) -> Self {
        Self { program }
    }
}

/// Byte positions in a kept shell are absolute, including on a new stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct KeptShell {
    /// Enabled private modes at `first` when attachment misses a prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<Vec<u16>>,
    pub id: String,
    /// Absolute offset of the oldest retained output byte, or `next` if empty.
    pub first: u64,
    /// Absolute offset just past the output produced so far.
    pub next: u64,
    pub columns: u16,
    pub rows: u16,
}

impl KeptShell {
    pub fn new(id: String, first: u64, next: u64, columns: u16, rows: u16) -> Self {
        Self {
            id,
            first,
            next,
            columns,
            rows,
            modes: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ListedShell {
    #[serde(flatten)]
    pub shell: KeptShell,
    pub cwd: HostPath,
    /// Unix seconds.
    pub opened_at: u64,
    /// Whether a stream currently owns the shell. Attaching replaces that stream.
    pub attached: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    /// Unix seconds when detached retention ends, absent while attached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
    /// Final stream status if the shell has ended but output remains available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<super::HostStreamEnd>,
}

impl ListedShell {
    pub fn new(shell: KeptShell, cwd: HostPath, opened_at: u64, attached: bool) -> Self {
        Self {
            shell,
            cwd,
            opened_at,
            attached,
            program: None,
            expires_at: None,
            end: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostShellListParams {}

impl HostShellListParams {
    pub fn new() -> Self {
        Self {}
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostShellListResponse {
    pub shells: Vec<ListedShell>,
}

impl HostShellListResponse {
    pub fn new(shells: Vec<ListedShell>) -> Self {
        Self { shells }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostShellAttachParams {
    pub id: String,
    /// Absolute offset of the next byte wanted. Replay starts at `first` if older.
    pub offset: u64,
}

impl HostShellAttachParams {
    pub fn new(id: String, offset: u64) -> Self {
        Self { id, offset }
    }
}

pub type HostShellAttachResponse = HostShellOpenResponse;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostShellEndParams {
    pub id: String,
}

impl HostShellEndParams {
    pub fn new(id: String) -> Self {
        Self { id }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostShellEndResponse {}

impl HostShellEndResponse {
    pub fn new() -> Self {
        Self {}
    }
}

#[cfg(test)]
#[path = "shell_tests.rs"]
mod tests;
