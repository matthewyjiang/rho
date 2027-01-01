//! Whether a daemon compresses what it sends a connection
//! ([`Compression`]), and which of its messages share no compression
//! context with the rest.

use std::{
    fmt,
    sync::atomic::{AtomicUsize, Ordering},
};

use serde::Deserialize;
use serde_json::Value;

use crate::{
    compression_switch::{Switch, COMPRESSION_ENV},
    jsonrpc::CompressionContext,
    methods::ClientInfo,
    server_device::DeviceCall,
    server_global_files::GlobalFilesCall,
    server_host::HostCall,
    server_host_fs::FsCall,
    server_mesh::MeshCall,
    server_skills::SkillsCall,
    server_sync::SyncCall,
    Compression,
};

/// How many connections a daemon compresses at once. Each holds about
/// 2.2 MiB of compressor state ([`crate::ZSTD_MAX_WINDOW_BYTES`]), so these
/// hold about 70 MiB; a daemon serving more sends the rest uncompressed.
// A daemon in daily use had 7 connections open, of which only remote ones
// ask for compression, so 32 is never reached but by a leak or a flood.
pub const MAX_COMPRESSED_CONNECTIONS: usize = 32;

/// What a daemon hears of the compression its clients ask for, which
/// [`crate::Service::compression`] hands out. Every method does nothing
/// unless overridden, so an implementor overrides what it handles.
pub trait CompressionHooks: Send + Sync {
    /// Called when `client` offered compression and the daemon sends it
    /// uncompressed instead, for `declined`, so a daemon can log why. It
    /// runs in the connection's read loop, after [`crate::Service::hello`],
    /// so it must return without waiting.
    fn declined(&self, client: &ClientInfo, declined: &CompressionDeclined) {
        let _ = (client, declined);
    }
}

/// What [`crate::Service::compression`] hands out unless overridden: hooks
/// that do nothing.
impl CompressionHooks for () {}

/// Why a daemon sends a connection uncompressed although its client offered
/// compression ([`CompressionHooks::declined`]).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CompressionDeclined {
    /// [`COMPRESSION_ENV`] is `off`.
    TurnedOff,
    /// `limit` connections, [`MAX_COMPRESSED_CONNECTIONS`], are compressed
    /// already.
    AtCapacity { limit: usize },
}

impl fmt::Display for CompressionDeclined {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TurnedOff => write!(formatter, "{COMPRESSION_ENV} is off"),
            Self::AtCapacity { limit } => write!(
                formatter,
                "{limit} connections are compressed already, the most a daemon compresses \
                 (MAX_COMPRESSED_CONNECTIONS)"
            ),
        }
    }
}

/// The compressed connections a daemon has open, up to its limit.
pub(crate) struct Slots {
    open: AtomicUsize,
    limit: usize,
}

/// This process's compressed connections.
pub(crate) static SLOTS: Slots = Slots::new(MAX_COMPRESSED_CONNECTIONS);

impl Slots {
    pub(crate) const fn new(limit: usize) -> Self {
        Self {
            open: AtomicUsize::new(0),
            limit,
        }
    }
}

/// One of [`Slots`], which the connection holding it compresses with
/// until it drops.
pub(crate) struct Compressing(&'static Slots);

impl Drop for Compressing {
    fn drop(&mut self) {
        self.0.open.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The codecs a hello's `compression` offers, read leniently: a value that
/// is not a list of codecs, such as a client's `null`, offers none, rather
/// than refusing the hello it came with.
pub(crate) fn offer(params: Option<&Value>) -> Vec<Compression> {
    params
        .and_then(|params| params.get("compression"))
        .and_then(|offer| Vec::<Compression>::deserialize(offer).ok())
        .unwrap_or_default()
}

/// Whether to compress a connection whose client offered `offer`, with
/// the daemon's `switch`: a slot of `slots` to compress it with, nothing
/// when the client offered no codec this daemon writes, which a browser
/// build, with no encoder, never does, or why the daemon declined.
pub(crate) fn choose(
    offer: &[Compression],
    switch: Switch,
    slots: &'static Slots,
) -> Result<Option<Compressing>, CompressionDeclined> {
    if cfg!(target_family = "wasm") || !offer.contains(&Compression::Zstd) {
        return Ok(None);
    }
    if switch == Switch::Off {
        return Err(CompressionDeclined::TurnedOff);
    }
    let mut open = slots.open.load(Ordering::Acquire);
    loop {
        if open >= slots.limit {
            return Err(CompressionDeclined::AtCapacity { limit: slots.limit });
        }
        match slots
            .open
            .compare_exchange_weak(open, open + 1, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => return Ok(Some(Compressing(slots))),
            Err(now) => open = now,
        }
    }
}

/// Methods whose answers, and notifications, may carry credentials:
/// host details, streams and files, auth, settings sync, configuration,
/// hooks, whose commands can hold tokens, the user's global instructions,
/// prompt templates, per-model prompts, skills and extension diagnostics,
/// whose text may, MCP servers' configuration and secrets, device pairings,
/// and machines' link codes.
const SEALED_PREFIXES: [&str; 16] = [
    "rho/auth/",
    "rho/config/",
    DeviceCall::PREFIX,
    "rho/extensions/",
    FsCall::PREFIX,
    "rho/hooks/",
    HostCall::PREFIX,
    GlobalFilesCall::INSTRUCTIONS,
    "rho/mcp/config/",
    "rho/mcp/secret/",
    MeshCall::PREFIX,
    GlobalFilesCall::MODEL_PROMPTS,
    GlobalFilesCall::PROMPT_TEMPLATES,
    "rho/session/export/",
    SkillsCall::PREFIX,
    SyncCall::PREFIX,
];

/// The context of the answer to a `method` request with `params`: sealed
/// when the method may carry credentials, or the request a client's
/// `environment`.
pub(crate) fn response_context(method: &str, params: Option<&Value>) -> CompressionContext {
    let environment = params
        .and_then(Value::as_object)
        .is_some_and(|params| params.contains_key("environment"));
    if environment {
        CompressionContext::Sealed
    } else {
        notification_context(method)
    }
}

/// The context of a `method` notification: sealed when the method may
/// carry credentials.
pub(crate) fn notification_context(method: &str) -> CompressionContext {
    if SEALED_PREFIXES
        .iter()
        .any(|prefix| method.starts_with(prefix))
    {
        CompressionContext::Sealed
    } else {
        CompressionContext::Shared
    }
}

#[cfg(test)]
#[path = "server_compression_tests.rs"]
mod tests;
