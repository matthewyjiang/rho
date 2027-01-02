//! `token-uses.json`: when each token was last used, and by which MCP
//! client, as the HTTP servers saw it.
//!
//! A server notes each use in memory ([`UseRecorder::note`]) and merges
//! them into the file in the background: a token's first use since the
//! server started at once, so a client that just connected shows, and
//! later ones at most once per [`WRITE_INTERVAL`]. Each merge takes
//! `token-uses.lock`, reads the file, keeps the later use of each token,
//! and replaces the file, so servers that run at once lose none of each
//! other's, and keeps only the tokens that exist then, so a revoked
//! token's use is not written back. A merge that fails is tried again
//! after the interval. Uses noted in the last interval before a server
//! stops are lost.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::Context;
use rho_providers::file_lock::FileLock;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::app::mcp_server::{token_store::Accounts, tokens::TokenSet};
use rho_atomic_file::{write_bytes_atomically_with_durability, WriteDurability};

const FILE: &str = "token-uses.json";
const LOCK: &str = "token-uses.lock";

/// The least time between two merges by one server, but for a token's
/// first use since it started.
//
// Last use is shown to the minute ("used 2 min ago"), as a paired device's
// last seen is, which the bridge writes at most once a minute for the same
// reason (`daemon_http::server::LAST_SEEN_INTERVAL`). A merge (lock, read,
// merge, write, rename) of a 20-token file took a median of 62 us and a
// p95 of 127 us (one Linux workstation, debug build, 200 merges), so the
// interval is not about time: a busy client calls many times a minute, and
// each call would rewrite the file for a value shown to the minute.
pub(crate) const WRITE_INTERVAL: Duration = Duration::from_secs(60);

/// The most characters of a client's name or version kept.
//
// A label for a person: the hosts this server is registered with name
// themselves in under 30 characters ("claude-ai", "Visual Studio Code",
// "cursor-vscode", "rho"), and versions are semver strings. Four times
// that leaves room for any real name, while a client cannot make every
// `rho/mcp/get` carry megabytes of one (rmcp takes 4 MiB requests).
const MAX_LABEL_CHARS: usize = 128;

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

/// An MCP client, as its `clientInfo` names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UsedBy {
    pub(crate) name: String,
    pub(crate) version: String,
}

impl UsedBy {
    /// The client that named itself `name` at `version`, each without
    /// control characters and cut to [`MAX_LABEL_CHARS`].
    pub(crate) fn named(name: &str, version: &str) -> Self {
        let label = |text: &str| -> String {
            text.chars()
                .filter(|character| !character.is_control())
                .take(MAX_LABEL_CHARS)
                .collect()
        };
        Self {
            name: label(name),
            version: label(version),
        }
    }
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

/// The uses recorded in `dir`, `<rho home>/mcp-serve`: none when there is
/// no file, or, said in a warning, when it cannot be read, as one a newer
/// rho wrote in a shape this one does not know. The next merge replaces it.
pub(crate) fn load(dir: &Path) -> TokenUses {
    let path = dir.join(FILE);
    let read = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("{} does not parse", path.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(TokenUses::default()),
        Err(error) => Err(error).with_context(|| format!("could not read {}", path.display())),
    };
    read.unwrap_or_else(|error| {
        tracing::warn!(target: "rho_coding_agent::app::mcp_server::status::uses", error = %format!("{error:#}"), "reading no MCP token uses");
        TokenUses::default()
    })
}

/// The client that used token `token` last, as `dir` records it: none
/// until a client that named itself used it.
pub(crate) fn last_client(dir: &Path, token: &str) -> Option<UsedBy> {
    load(dir).0.remove(token).and_then(|use_| use_.client)
}

/// Changes the file in `dir` with `change`, under its lock.
fn update(dir: &Path, change: impl FnOnce(&mut TokenUses)) -> anyhow::Result<()> {
    rho_atomic_file::create_private_dir(dir)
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
    let _lock = FileLock::acquire(lock)
        .with_context(|| format!("could not lock {}", lock_path.display()))?;
    let mut uses = load(dir);
    change(&mut uses);
    let path = dir.join(FILE);
    let mut contents = serde_json::to_vec_pretty(&uses)?;
    contents.push(b'\n');
    write_bytes_atomically_with_durability(&path, &contents, WriteDurability::Replaceable)
        .with_context(|| format!("could not write {}", path.display()))
}

/// Forgets token `token`'s uses in `dir`, as once it is revoked, so a new
/// token of that name starts with none.
pub fn forget(dir: &Path, token: &str) -> anyhow::Result<()> {
    if !dir.join(FILE).exists() {
        return Ok(());
    }
    update(dir, |uses| {
        uses.0.remove(token);
    })
}

/// Notes one server's token uses and merges them into the file in the
/// background. Cloned for each MCP session the server serves.
#[derive(Clone)]
pub(crate) struct UseRecorder(Arc<Pending>);

struct Pending {
    noted: Mutex<Noted>,
    /// Something was noted.
    any: Notify,
}

#[derive(Default)]
struct Noted {
    uses: TokenUses,
    /// Every token this server has noted a use of.
    seen: BTreeSet<String>,
    /// A token this server had not seen before was noted since the last
    /// merge, which so comes at once.
    first: bool,
}

impl Pending {
    fn noted(&self) -> std::sync::MutexGuard<'_, Noted> {
        self.noted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl UseRecorder {
    /// Starts merging the uses noted into the file in `dir`, `<rho
    /// home>/mcp-serve`, for as long as the process runs, those of tokens
    /// that `accounts` still has.
    pub(crate) fn start(dir: PathBuf, accounts: Accounts) -> Self {
        let pending = Arc::new(Pending {
            noted: Mutex::default(),
            any: Notify::new(),
        });
        tokio::spawn(merge_noted(Arc::clone(&pending), dir, accounts));
        Self(pending)
    }

    /// Notes that a client used `token` now, naming itself `client`, if it
    /// did.
    pub(crate) fn note(&self, token: &str, client: Option<UsedBy>) {
        let use_ = TokenUse {
            last_used: super::unix_now(),
            client,
        };
        {
            let mut noted = self.0.noted();
            noted
                .uses
                .merge(TokenUses(BTreeMap::from([(token.to_owned(), use_)])));
            if noted.seen.insert(token.to_owned()) {
                noted.first = true;
            }
        }
        self.0.any.notify_one();
    }
}

/// Merges what `pending` noted into the file in `dir` once something is
/// noted, then waits out [`WRITE_INTERVAL`], cut short only by a token
/// noted for the first time, before the next merge. A merge that fails
/// puts its uses back, to be tried after the interval.
async fn merge_noted(pending: Arc<Pending>, dir: PathBuf, accounts: Accounts) {
    loop {
        // A use noted since the last take left a permit, so this waits only
        // while nothing is pending.
        if pending.noted().uses.0.is_empty() {
            pending.any.notified().await;
        }
        let uses = {
            let mut noted = pending.noted();
            noted.first = false;
            std::mem::take(&mut noted.uses)
        };
        let (dir, accounts) = (dir.clone(), accounts.clone());
        let failed = match tokio::task::spawn_blocking(move || {
            // Filtered under the file's lock, which `forget` takes after
            // the revoke is saved, so a revoked token's use cannot slip in
            // between.
            update(&dir, |kept| {
                kept.merge(of_live_tokens(uses.clone(), &accounts))
            })
            .map_err(|error| (error, uses))
        })
        .await
        {
            Ok(Ok(())) => None,
            Ok(Err((error, uses))) => {
                tracing::warn!(target: "rho_coding_agent::app::mcp_server::status::uses", error = %format!("{error:#}"), "could not record MCP token uses; trying again later");
                Some(uses)
            }
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::app::mcp_server::status::uses", %error, "the MCP token uses writer stopped");
                None
            }
        };
        if let Some(uses) = failed {
            pending.noted().uses.merge(uses);
        }
        let interval = tokio::time::sleep(WRITE_INTERVAL);
        tokio::pin!(interval);
        loop {
            tokio::select! {
                () = &mut interval => break,
                () = pending.any.notified() => if pending.noted().first {
                    break;
                },
            }
        }
    }
}

/// `uses` of the tokens that exist now, so a use noted just before its
/// token was revoked is not written back after `rho mcp token revoke`
/// forgot it. A token store that cannot be read keeps them all.
fn of_live_tokens(mut uses: TokenUses, accounts: &Accounts) -> TokenUses {
    match accounts.load::<TokenSet>() {
        Ok(tokens) => uses
            .0
            .retain(|name, _| tokens.tokens.iter().any(|token| token.name == *name)),
        Err(error) => {
            tracing::warn!(target: "rho_coding_agent::app::mcp_server::status::uses", error = %format!("{error:#}"), "could not read the MCP server tokens; recording every use");
        }
    }
    uses
}

#[cfg(test)]
#[path = "uses_tests.rs"]
mod tests;
