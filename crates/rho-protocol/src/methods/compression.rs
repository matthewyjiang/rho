//! Compressing what the daemon sends a client, which the client asks for in
//! its hello ([`super::HelloParams::compression`]) and the daemon picks in its
//! answer ([`super::HelloResponse::compression`]).
//!
//! Only the daemon's side is compressed: what a client sends, small and
//! carrying its environment's credentials, stays as it is. A client offers
//! it for a slow link, such as a remote daemon's; on a local socket it
//! costs CPU and saves nothing.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
