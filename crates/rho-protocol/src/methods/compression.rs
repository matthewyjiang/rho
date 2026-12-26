//! Compressing what the daemon sends a client, which the client asks for in
//! its hello ([`HelloQuery::compression`]) and the daemon picks in its
//! answer ([`super::HelloAnswer::compression`]).
//!
//! Only the daemon's side is compressed: what a client sends, small and
//! carrying its environment's credentials, stays as it is. A client offers
//! it for a slow link, such as a remote daemon's; on a local socket it
//! costs CPU and saves nothing.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::HelloParams;

/// The largest window a daemon's [`Compression::Zstd`] frames declare:
/// 1 MiB. A client may refuse a frame that declares more, and end the
/// connection.
// Measured on the study's recorded streams, a 1 MiB window compresses a p99
// replay 2.90 times where 128 KiB does 2.71. At level 3 the daemon's
// compressor then holds about 2.2 MiB per connection, and a client's
// decoder about 1.5 MiB.
pub const ZSTD_MAX_WINDOW_BYTES: u64 = 1 << 20;

/// How the daemon compresses what it sends after its hello answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Compression {
    /// Zstandard (RFC 8878). Every byte the daemon sends after its hello
    /// answer's line is a sequence of zstd frames, which decompress to the
    /// same newline-ended JSON lines, each at most
    /// [`crate::MAX_LINE_BYTES`] once decompressed. The daemon flushes
    /// after each message, so a client decodes each as it arrives. It may
    /// end a frame and start another between two messages, as around a
    /// message that may carry secrets, such as one with a client's
    /// `environment` or credentials, which then shares no compression
    /// context with the rest. Each frame's header declares its window, at
    /// most [`ZSTD_MAX_WINDOW_BYTES`], and none is single-segment, which
    /// would size its window by its content. The connection may end inside
    /// a frame, right after a whole line: that is a clean close.
    Zstd,
    /// A value a newer client offers that this crate does not know; the
    /// daemon never picks it, and a client whose answer names it cannot
    /// read what follows, and closes the connection.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What [`super::HELLO`] reads: [`HelloParams`], flat, and what that struct
/// cannot take in a protocol minor. A daemon that reads only
/// [`HelloParams`] ignores the rest.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add compression, host_info, hooks_setting, bridge_device and bridge_peer to HelloParams and remove HelloQuery and HelloQueried.
///
/// `HelloParams` has only public fields and is not `#[non_exhaustive]`, so
/// a field is a major change. Until then the schema publishes
/// [`super::HELLO`] with this type, and a client that offers compression
/// sends it with [`super::HelloQueried`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HelloQuery {
    #[serde(flatten)]
    pub params: HelloParams,
    /// The codecs the client reads the daemon's messages in, the one it
    /// prefers first, for the daemon to compress what it sends after its
    /// answer. The daemon picks one or none, and says which in
    /// [`super::HelloAnswer::compression`]; empty, or from a daemon that
    /// predates compression, nothing is compressed. A daemon may decline,
    /// as past its cap of compressed connections, and logs why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compression: Vec<Compression>,
    /// Asks the daemon to answer with what [`super::HOST_INFO`] would, as
    /// [`super::HelloAnswer::host_info`], saving that round trip. Only a
    /// person's frontend that declares [`super::ClientCapability::Answer`]
    /// gets it, from a daemon that serves host calls
    /// ([`super::DaemonFeature::Host`]); the answer waits for it as long as
    /// [`super::HOST_INFO`] would, holding up what the client sent after
    /// the hello.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub host_info: bool,
    /// The client knows the daemon's setting that trusts projects' hooks
    /// (`behavior.trust_project_hooks`): a request of its whose
    /// `environment` leaves out `RHO_TRUST_PROJECT_HOOKS`, or has it empty,
    /// goes by that setting. From any other client such a request trusts no
    /// project's hooks, as its own switch for them may be off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hooks_setting: bool,
    /// The bridge device whose token opened the connection: the name of
    /// the token `rho daemon serve --http` authenticated the WebSocket
    /// with, which the bridge sets on every hello it relays, replacing any
    /// the client sent. A client sends none itself.
    ///
    /// The daemon cannot tell the bridge's connection from another of the
    /// same user's processes, so it trusts this only as far as it trusts
    /// that user: it marks the caller's own device
    /// ([`crate::Caller::bridge_device`]), which decides only which device
    /// a call acting for the caller's own device acts for, such as a push
    /// registration ([`crate::DEVICE_PUSH_REGISTER`]), and grants nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_device: Option<String>,
    /// The linked machine whose token opened the connection, by its
    /// daemon's id and the name this machine calls it: the bridge sets it
    /// on every hello it relays for such a token, with the role `agent`
    /// and no capabilities, replacing whatever the client sent, and
    /// removes it from every other. A client sends none itself.
    ///
    /// Trusted as [`Self::bridge_device`] is. It only narrows: such a
    /// connection may only control sessions, within what this machine lets
    /// that machine do ([`crate::Caller::bridge_peer`]). A hello that
    /// carries one the daemon cannot read, or with another role or a
    /// capability, is [`crate::ErrorCode::InvalidParams`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_peer: Option<super::DaemonIdentity>,
}

impl From<HelloParams> for HelloQuery {
    fn from(params: HelloParams) -> Self {
        Self::new(params)
    }
}

impl HelloQuery {
    /// `params`, asking for nothing compressed.
    pub fn new(params: HelloParams) -> Self {
        Self {
            params,
            compression: Vec::new(),
            host_info: false,
            hooks_setting: false,
            bridge_device: None,
            bridge_peer: None,
        }
    }

    /// Asks for the daemon's machine in the answer ([`Self::host_info`]).
    pub fn with_host_info(mut self) -> Self {
        self.host_info = true;
        self
    }

    /// Says the client knows the daemon's hooks setting
    /// ([`Self::hooks_setting`]).
    pub fn with_hooks_setting(mut self) -> Self {
        self.hooks_setting = true;
        self
    }

    /// Offers `compression`, the preferred first.
    pub fn with_compression(mut self, compression: Vec<Compression>) -> Self {
        self.compression = compression;
        self
    }
}

#[cfg(test)]
#[path = "compression_tests.rs"]
mod tests;
