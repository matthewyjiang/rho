//! `token-uses.json`: when each token was last used, and by which MCP
//! client, as the HTTP servers saw it.
//!
//! A server notes each use in memory ([`UseRecorder::note`]) and merges
//! them into the file in the background: the first at once, so a client
//! that just connected shows, then at most once per [`WRITE_INTERVAL`].
//! Each merge takes `token-uses.lock`, reads the file, keeps the later use
//! of each token, and replaces the file, so servers that run at once lose
//! none of each other's. Uses noted in the last interval before a server
//! stops are lost.

use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::Context;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::config_writer::{write_bytes_atomically_with_durability, WriteDurability};

const FILE: &str = "token-uses.json";
const LOCK: &str = "token-uses.lock";

/// The least time between two merges by one server.
//
// Last use is shown to the minute ("used 2 min ago"), as a paired device's
// last seen is, which the bridge writes at most once a minute for the same
// reason (`daemon_http::server::LAST_SEEN_INTERVAL`). A merge (lock, read,
// merge, write, rename) of a 20-token file took a median of 62 us and a
// p95 of 127 us (one Linux workstation, debug build, 200 merges), so the
// interval is not about time: a busy client calls many times a minute, and
// each call would rewrite the file for a value shown to the minute.
pub(crate) const WRITE_INTERVAL: Duration = Duration::from_secs(60);

/// Every token's last use, by token name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct TokenUses(pub(crate) BTreeMap<String, TokenUse>);

/// One token's last use.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TokenUse {
    /// Unix time, in seconds.
    pub(crate) last_used: u64,
    /// The client that used it last, as it named itself; absent until one
    /// that named itself did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) client: Option<UsedBy>,
}

/// An MCP client, as its `initialize` request's `clientInfo` names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UsedBy {
    pub(crate) name: String,
    pub(crate) version: String,
}

impl TokenUses {
    /// Takes in `newer`: for each token, the later use, and the latest
    /// client named, even by an earlier use when the later one named none.
    pub(crate) fn merge(&mut self, newer: Self) {
        for (token, use_) in newer.0 {
            let merged = match self.0.remove(&token) {
                None => use_,
                Some(kept) if kept.last_used > use_.last_used => TokenUse {
                    client: kept.client.or(use_.client),
                    ..kept
                },
                Some(kept) => TokenUse {
                    client: use_.client.or(kept.client),
                    ..use_
                },
            };
            self.0.insert(token, merged);
        }
    }
}

/// The uses recorded in `dir`, `<rho home>/mcp-serve`; none when there is
/// no file.
pub(crate) fn load(dir: &Path) -> anyhow::Result<TokenUses> {
    let path = dir.join(FILE);
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("{} does not parse", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(TokenUses::default()),
        Err(error) => Err(error).with_context(|| format!("could not read {}", path.display())),
    }
}

/// Merges `uses` into the file in `dir`, under its lock. A file that does
/// not parse is replaced, so it does not stop every later merge.
fn merge_into(dir: &Path, uses: TokenUses) -> anyhow::Result<()> {
    crate::daemon::create_private_dir(dir)
        .with_context(|| format!("could not create {}", dir.display()))?;
    let lock_path = dir.join(LOCK);
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("could not open {}", lock_path.display()))?;
    // Held only for one read and one write, by servers of this rho home.
    FileExt::lock_exclusive(&lock)
        .with_context(|| format!("could not lock {}", lock_path.display()))?;
    let mut merged = load(dir).unwrap_or_else(|error| {
        tracing::warn!(error = %format!("{error:#}"), "replacing the MCP token uses file");
        TokenUses::default()
    });
    merged.merge(uses);
    let path = dir.join(FILE);
    let mut contents = serde_json::to_vec_pretty(&merged)?;
    contents.push(b'\n');
    write_bytes_atomically_with_durability(&path, &contents, WriteDurability::Replaceable)
        .with_context(|| format!("could not write {}", path.display()))
}

/// Notes one server's token uses and merges them into the file in the
/// background. Cloned for each MCP session the server serves.
#[derive(Clone)]
pub(crate) struct UseRecorder(Arc<Pending>);

struct Pending {
    uses: Mutex<TokenUses>,
    noted: Notify,
}

impl UseRecorder {
    /// Starts merging the uses noted into the file in `dir`, `<rho
    /// home>/mcp-serve`, for as long as the process runs.
    pub(crate) fn start(dir: PathBuf) -> Self {
        let pending = Arc::new(Pending {
            uses: Mutex::new(TokenUses::default()),
            noted: Notify::new(),
        });
        tokio::spawn(merge_noted(Arc::clone(&pending), dir));
        Self(pending)
    }

    /// Notes that a client used `token` now, naming itself `client`, if it
    /// did.
    pub(crate) fn note(&self, token: &str, client: Option<UsedBy>) {
        let use_ = TokenUse {
            last_used: unix_now(),
            client,
        };
        self.0
            .uses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .merge(TokenUses(BTreeMap::from([(token.to_owned(), use_)])));
        self.0.noted.notify_one();
    }
}

/// Merges what `pending` noted into the file in `dir` once something is
/// noted, then waits [`WRITE_INTERVAL`] before the next merge. A use noted
/// meanwhile leaves `noted` a permit, so it is merged right after.
async fn merge_noted(pending: Arc<Pending>, dir: PathBuf) {
    loop {
        pending.noted.notified().await;
        let uses =
            std::mem::take(&mut *pending.uses.lock().unwrap_or_else(PoisonError::into_inner));
        let dir = dir.clone();
        match tokio::task::spawn_blocking(move || merge_into(&dir, uses)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                tracing::warn!(error = %format!("{error:#}"), "could not record MCP token uses");
            }
            Err(error) => tracing::warn!(%error, "the MCP token uses writer stopped"),
        }
        tokio::time::sleep(WRITE_INTERVAL).await;
    }
}

/// Unix time, in seconds.
pub(super) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[cfg(test)]
#[path = "uses_tests.rs"]
mod tests;
