use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::Arc;

/// Why a [`Connection`](crate::Connection) stopped. Every call that was
/// waiting, and every call made afterwards, fails with this reason.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CloseReason {
    /// The browser closed its end of the pipe. Only a connection whose
    /// browser rho did not launch closes for this reason.
    #[error("the browser closed the pipe")]
    PipeClosed,
    /// Reading from or writing to the pipe failed.
    #[error("the pipe failed: {0}")]
    Io(Arc<str>),
    /// The browser sent something that is not a CDP message.
    #[error("the browser sent a malformed message: {0}")]
    Malformed(Arc<str>),
    /// The browser process exited. When rho launched the browser, its exit
    /// closes the connection even if the pipe ended first, or stays open
    /// because another child process on Windows holds a copy of the
    /// browser's end.
    #[error("the browser exited ({0})")]
    Exited(ExitStatus),
}

/// A failed CDP call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CdpError {
    /// The browser answered with a protocol error.
    #[error("{method} failed: {message} (code {code})")]
    Protocol {
        method: String,
        code: i64,
        message: String,
    },
    /// The connection closed before the browser answered.
    #[error("{method} failed: {reason}")]
    Closed { method: String, reason: CloseReason },
    /// The call's session detached, for example because its tab closed,
    /// before the browser answered.
    #[error("{method} failed: the session detached")]
    Detached { method: String },
    /// The command's parameters could not be written as JSON.
    #[error("could not encode the {method} params: {detail}")]
    Encode { method: String, detail: String },
    /// The browser's answer did not have the shape this crate expects.
    #[error("could not decode the {method} result: {detail}")]
    Decode { method: String, detail: String },
    /// The frame that was asked no longer shows the document it was asked
    /// about.
    #[error("the frame shows another document")]
    AnotherDocument,
}

/// A browser that could not be started.
#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    /// The pipe to the browser, or the threads that serve it, could not be
    /// set up.
    #[error("could not set up the pipe to the browser: {0}")]
    Pipe(#[source] std::io::Error),
    /// The executable could not be started.
    #[error("could not run {}: {source}", executable.display())]
    Spawn {
        executable: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The browser started but did not answer its first CDP call.
    #[error("the browser started but did not answer: {0}")]
    Handshake(#[source] CdpError),
    /// The browser exited before it answered its first CDP call. On Linux,
    /// a sandbox that cannot start ends the browser with `SIGTRAP`.
    #[error("the browser exited before it answered ({status})")]
    Exited { status: ExitStatus },
    /// The browser did not answer its first CDP call in time.
    #[error("the browser did not answer within {limit:?} (LaunchOptions::handshake_timeout)")]
    HandshakeTimeout { limit: std::time::Duration },
}
