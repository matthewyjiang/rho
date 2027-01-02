//! A person's frontend working on the daemon's machine through the daemon,
//! as it would through ssh: what the machine is ([`HOST_INFO`]), and the
//! byte streams that carry what host calls read, such as a file or a diff,
//! a piece at a time ([`HOST_STREAM_READ`], [`HOST_STREAM_CLOSE`]).
//!
//! Every method here needs [`super::ClientCapability::Answer`]: each reads
//! the user's files or environment, which may hold secrets, and an agent's
//! session control must not reach them around its sessions' approvals.

use std::{fmt, num::NonZeroU32};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::ClientEnvironment;
use crate::MAX_LINE_BYTES;

/// What the daemon's machine is: its home folders, its kind of paths, and
/// the environment a login shell there starts with. A hello can ask for it
/// in its answer instead ([`super::HelloParams::host_info`]); this says why
/// the machine could not be read.
pub const HOST_INFO: &str = "rho/host/info";
/// Read the next bytes of a stream a host call opened.
pub const HOST_STREAM_READ: &str = "rho/host/stream/read";
/// Close a stream a host call opened, stopping the work that feeds it.
pub const HOST_STREAM_CLOSE: &str = "rho/host/stream/close";

/// The most bytes one [`HOST_STREAM_READ`] answers, whatever it asks for: as
/// many as fit one JSON-RPC message ([`MAX_LINE_BYTES`]) once
/// base64-encoded, less 64 KiB for the rest of the message, about 12 MiB.
pub const HOST_STREAM_READ_MAX_BYTES: u32 = ((MAX_LINE_BYTES - 64 * 1024) / 4 * 3) as u32;

/// The most streams one connection holds open; a host call that would open
/// one more fails with [`crate::ErrorCode::TooManyHostStreams`].
//
// A tripwire for a client that leaks streams, each of which may hold a
// process on the machine. rho-ui, the client host calls are for, runs at
// most 5 scripts and 10 terminal shells at once on a machine over ssh
// (sshd's default `MaxSessions` of 10 bounds both), so 64 leaves it room
// several times over.
pub const HOST_STREAM_LIMIT: u32 = 64;

/// The most reads of one stream that wait at once: the read the stream
/// answers next and the [queued](HostStreamReadParams::queue) ones behind
/// it. One more gets [`crate::ErrorCode::InvalidParams`].
//
// Through a proxy delaying each way 32.5 ms (65 ms round trip), the echo
// of keys typed 30 ms apart into `cat` under a shell's stream came back,
// p50/p90 over 200 keys, 3 runs: one read waiting 104-107/131-136 ms, two
// 85-86/99-101 ms, three 73-74/74 ms, as ssh through the same proxy does
// in 67/67-68 ms (the rest is the 5 ms linger). Keys 150 ms apart came
// back in 74/74-75 ms whatever waited. A client keeps about one read per
// key it types in a round trip, plus one.
pub const HOST_STREAM_READS_WAITING: u32 = 3;

/// The most bytes of the words an ending carries, a
/// [`HostStreamEnd::Failed`] message or a [`HostStreamEnd::Signaled`]
/// signal, which [`HostStreamEnd::failed`] and [`HostStreamEnd::signaled`]
/// cut longer ones to, so a read that answers
/// [`HOST_STREAM_READ_MAX_BYTES`] and its ending still fits one message.
///
/// NEXT_MAJOR(rho-protocol): rename HOST_STREAM_FAILURE_MAX_BYTES to HOST_STREAM_END_WORDS_MAX_BYTES, as it bounds a shell's signal too.
pub const HOST_STREAM_FAILURE_MAX_BYTES: usize = 4 * 1024;

/// Params of [`HOST_INFO`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostInfoParams {}

/// Result of [`HOST_INFO`]. Protocol minors may add fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostInfo {
    /// The user's home folder.
    pub home: HostPath,
    /// Rho's home folder: `RHO_HOME`, or `.rho` in [`Self::home`].
    pub rho_home: HostPath,
    /// The operating system, as Rust's `std::env::consts::OS` names it,
    /// such as `linux`, `macos` or `windows`.
    pub os: String,
    /// The processor, as Rust's `std::env::consts::ARCH` names it, such as
    /// `x86_64` or `aarch64`.
    pub arch: String,
    /// How the machine spells paths.
    pub paths: PathStyle,
    /// The user's login shell, as the machine's account database names it
    /// (passwd on Unix); absent where there is none, as on Windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<HostPath>,
    /// The environment a login shell there starts with, which a client
    /// gives the sessions it opens as their environment, as it would the
    /// one ssh found. On Unix it is what [`Self::shell`] printed as a login
    /// shell when the daemon first needed it, kept until the daemon
    /// restarts; where that shell fails, what it would have started with.
    /// On Windows it is the daemon's own.
    /// It may hold secrets, such as a token a login file exports.
    pub login_environment: ClientEnvironment,
}

impl HostInfo {
    /// The machine whose home is `home` and rho's home `rho_home`, of the
    /// kind this crate was built for, with `login_environment` and no
    /// shell.
    pub fn new(home: HostPath, rho_home: HostPath, login_environment: ClientEnvironment) -> Self {
        Self {
            home,
            rho_home,
            os: std::env::consts::OS.to_owned(),
            arch: std::env::consts::ARCH.to_owned(),
            paths: PathStyle::native(),
            shell: None,
            login_environment,
        }
    }

    /// The same machine, whose login shell is `shell`.
    pub fn with_shell(mut self, shell: Option<HostPath>) -> Self {
        self.shell = shell;
        self
    }
}

/// A path on the daemon's machine, spelled as that machine spells it
/// ([`PathStyle`]): a client joins and splits it by that style, never its
/// own, since a Windows machine's paths reach a Unix client and the other
/// way round. A path that is not UTF-8 cannot travel as one.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct HostPath(String);

impl HostPath {
    pub fn new(path: impl Into<String>) -> Self {
        Self(path.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HostPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// How a machine spells paths, which a client needs to join and show the
/// paths host calls take and answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PathStyle {
    /// `/home/me/project`.
    Unix,
    /// `C:\Users\me\project`.
    Windows,
    /// A style a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl PathStyle {
    /// The style of the machine this crate was built for.
    pub const fn native() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }
}

/// A byte stream a host call opened, which only the connection that made
/// the call can read or close, and which closes with that connection.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct HostStreamId(String);

impl HostStreamId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HostStreamId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Params of [`HOST_STREAM_READ`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostStreamReadParams {
    pub stream: HostStreamId,
    /// How many of the stream's bytes the client has read: where this read
    /// starts. One other than the daemon answered is
    /// [`crate::ErrorCode::InvalidParams`], so a client that dropped a read
    /// whose bytes the daemon sent anyway learns it lost them, rather than
    /// reading on past a hole. A [queued](Self::queue) read starts where
    /// the reads ahead of it stop, which its client cannot know yet: its
    /// `offset` may be behind that, not past it, and its answer's
    /// [`HostStreamReadResponse::offset`] says where it started.
    pub offset: u64,
    /// The most bytes to answer. The daemon answers no more than
    /// [`HOST_STREAM_READ_MAX_BYTES`] whatever this asks. A read's bytes
    /// hold up the connection's other messages, such as a session's events,
    /// while they cross the link, and the daemon's WebSocket bridge drops a
    /// client it hears nothing from for 60 s, so a client asks for what its
    /// link carries in a few seconds.
    pub max_bytes: NonZeroU32,
    /// Wait behind a read of the stream that waits already, rather than be
    /// refused, up to [`HOST_STREAM_READS_WAITING`] reads, so the next
    /// bytes find a read waiting on the daemon instead of one crossing the
    /// link: a terminal's echo comes back a round trip sooner. A client
    /// that keeps several reads of a stream sets it on every one, the
    /// first included, since reads sent together may start in any order.
    /// Answers may cross the link in another order than the reads took
    /// their bytes, so the client places each by its
    /// [`HostStreamReadResponse::offset`]. A queued read that finds the
    /// stream gone, as after another read answered its end, answers no
    /// bytes, [`HostStreamEnd::Closed`] and no `offset`: the stream's own
    /// ending is the one an answer with an `offset` carried, if any. Needs
    /// the [`super::DaemonFeature::HostStreamQueuedReads`] feature; an
    /// earlier daemon ignores it and refuses the read as waiting already.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queue: bool,
}

impl HostStreamReadParams {
    /// Read at most `max_bytes` of `stream`, from `offset`.
    pub fn new(stream: HostStreamId, offset: u64, max_bytes: NonZeroU32) -> Self {
        Self {
            stream,
            offset,
            max_bytes,
            queue: false,
        }
    }

    /// The same read, [queued](Self::queue) behind one that waits already.
    pub fn queued(mut self) -> Self {
        self.queue = true;
        self
    }
}

/// Result of [`HOST_STREAM_READ`]: the stream's next bytes, and whether they
/// are its last.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostStreamReadResponse {
    /// The bytes, base64-encoded: as many as the stream had ready, up to
    /// the read's `max_bytes`. Empty only with [`Self::end`].
    pub data: String,
    /// How the stream ended, on the read that answers its last bytes.
    /// After it, the stream is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<HostStreamEnd>,
    /// Where in the stream `data` starts. Every answer of a daemon that
    /// names [`super::DaemonFeature::HostStreamQueuedReads`] has it, but a
    /// queued read's that found the stream gone; an earlier daemon's has
    /// not, and starts where the read's `offset` said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
}

impl HostStreamReadResponse {
    /// `data`, base64-encoded, which `end` ends if set.
    pub fn new(data: String, end: Option<HostStreamEnd>) -> Self {
        Self {
            data,
            end,
            offset: None,
        }
    }

    /// The same answer, its `data` starting at `offset` in the stream.
    pub fn at(mut self, offset: u64) -> Self {
        self.offset = Some(offset);
        self
    }
}

/// How a stream ended. Protocol minors may add endings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum HostStreamEnd {
    /// It carried everything.
    Done,
    /// It stopped at the most bytes the call that opened it asked for,
    /// with more left.
    Truncated,
    /// The work feeding it failed partway, as a process that died or a
    /// connection that broke.
    #[non_exhaustive]
    Failed {
        /// Why, in words for people.
        message: String,
    },
    /// [`HOST_STREAM_CLOSE`] closed it while this read waited, or the
    /// connection is closing.
    Closed,
    /// The program writing it, a shell ([`super::HOST_SHELL_OPEN`]),
    /// exited with `code`. A daemon before 3.12 never sends it.
    #[non_exhaustive]
    Exited {
        /// As the machine reports it: 0 to 255 on Unix, any 32-bit value
        /// on Windows, such as `0xC000013A` for a console closed with
        /// Ctrl+C.
        code: u32,
    },
    /// The program writing it, a shell, was killed by a signal, on Unix. A
    /// daemon before 3.12 never sends it.
    #[non_exhaustive]
    Signaled {
        /// The signal, as the machine describes it for people, such as
        /// `Killed` or `Hangup`, at most [`HOST_STREAM_FAILURE_MAX_BYTES`].
        signal: String,
    },
    /// An ending a newer daemon sends that this crate does not know: treat
    /// it as [`Self::Failed`].
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl HostStreamEnd {
    /// [`Self::Failed`] because of `message`, cut to
    /// [`HOST_STREAM_FAILURE_MAX_BYTES`].
    pub fn failed(message: impl Into<String>) -> Self {
        Self::Failed {
            message: cut_for_ending(message.into()),
        }
    }

    /// [`Self::Exited`] with `code`.
    pub fn exited(code: u32) -> Self {
        Self::Exited { code }
    }

    /// [`Self::Signaled`] by `signal`, cut to
    /// [`HOST_STREAM_FAILURE_MAX_BYTES`].
    pub fn signaled(signal: impl Into<String>) -> Self {
        Self::Signaled {
            signal: cut_for_ending(signal.into()),
        }
    }
}

/// `text` cut to [`HOST_STREAM_FAILURE_MAX_BYTES`] on a character boundary,
/// so the largest read and its ending still fit one message.
fn cut_for_ending(mut text: String) -> String {
    if text.len() > HOST_STREAM_FAILURE_MAX_BYTES {
        let mut cut = HOST_STREAM_FAILURE_MAX_BYTES - '…'.len_utf8();
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push('…');
    }
    text
}

/// Params of [`HOST_STREAM_CLOSE`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostStreamCloseParams {
    pub stream: HostStreamId,
}

impl HostStreamCloseParams {
    /// Close `stream`.
    pub fn new(stream: HostStreamId) -> Self {
        Self { stream }
    }
}

/// Result of [`HOST_STREAM_CLOSE`]: the stream is closed, if it was open.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostStreamCloseResponse {}

/// `data` of [`crate::ErrorCode::TooManyHostStreams`]: the connection's limit
/// on open streams, which a call that would open one more was refused for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HostStreamLimit {
    /// The most streams one connection may hold open.
    pub limit: u32,
}

impl HostStreamLimit {
    /// A connection may hold `limit` streams open.
    pub fn new(limit: u32) -> Self {
        Self { limit }
    }
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
