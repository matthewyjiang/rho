//! Cross-process transactions for the MCP server's credential accounts:
//! its tokens (`tokens.rs`), its webhook targets (`webhooks.rs`), and the
//! remotes a hub reaches (`remotes/store.rs`), each one JSON entry.
//!
//! The OS credential account is shared across rho homes. Serialize mutations
//! per OS user, including file-backed stores, rather than keying a lock by
//! RHO_HOME, TMPDIR, or the server's runtime directory. Where that user's
//! lock file is, and what makes it theirs alone, is the platform's (see
//! `daemon::account_lock_path`). One lock guards every account: they change
//! only at a person's command, so they never wait on each other long.

use std::{path::Path, sync::Arc};

use anyhow::Context;
use rho_providers::credentials::CredentialStore;
use serde::{de::DeserializeOwned, Serialize};

use rho_daemon_link::daemon::{account_lock_path, lock_account_file};
use rho_sessions::credential_store::UntrackedCredentialStore;

/// The lock file's name in the account's home. It is named for the tokens,
/// which it guarded first; renaming it would let builds on either side of
/// the rename change the accounts at once.
const LOCK_FILE: &str = ".rho-mcp-tokens.lock";

/// What the lock guards, as its errors name it: the tokens, the webhook
/// targets, and the remotes.
const GUARDED: &str = "MCP server credentials";

/// A set kept as one JSON entry in the credential store, changed only in
/// [`update_at`]'s transaction, through [`update`], [`update_in`] or
/// [`Accounts::update`]. Implementors name the account and how errors
/// call the set; an absent entry is the empty set.
pub(crate) trait StoredSet: Default + Serialize + DeserializeOwned {
    /// The credential-store account that holds the set.
    const ACCOUNT: &'static str;
    /// What the set is, as errors name it, such as "MCP server tokens".
    const WHAT: &'static str;
    /// Cross-process lock file in the account's home. Defaults to the MCP
    /// server's lock file so existing MCP credential sets keep sharing it.
    const LOCK_FILE: &'static str = LOCK_FILE;
    /// Human-readable description of what `LOCK_FILE` guards.
    const GUARDED: &'static str = GUARDED;
}

/// The set saved in `store`, read past the store's per-process cache so a
/// change another process saved applies; empty when none is.
pub(crate) fn load<S: StoredSet>(store: &dyn CredentialStore) -> anyhow::Result<S> {
    Ok(load_if_present::<S>(store)?.unwrap_or_default())
}

/// Unlike a saved empty set, a missing record does not prove revocation.
pub(crate) fn load_if_present<S: StoredSet>(
    store: &dyn CredentialStore,
) -> anyhow::Result<Option<S>> {
    let Some(saved) = store
        .get_secret_fresh(S::ACCOUNT)
        .with_context(|| format!("could not read the {} from the credential store", S::WHAT))?
    else {
        return Ok(None);
    };
    // Where it breaks, not serde's own error, which can quote a saved value,
    // and this one goes to logs.
    serde_json::from_str(&saved).map(Some).map_err(|error| {
        anyhow::anyhow!(
            "the saved {} are damaged: line {}, column {}",
            S::WHAT,
            error.line(),
            error.column()
        )
    })
}

pub(crate) fn save<S: StoredSet>(set: &S, store: &dyn CredentialStore) -> anyhow::Result<()> {
    let encoded = serde_json::to_string(set)?;
    store
        .set_secret(S::ACCOUNT, &encoded)
        .with_context(|| format!("could not save the {} in the credential store", S::WHAT))
}

/// [`update_at`] in the store rho opened. CLI formatting and
/// printing happen only after this transaction succeeds.
pub(crate) fn update<S: StoredSet, T>(
    change: impl FnOnce(&mut S) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    update_in(&UntrackedCredentialStore, change)
}

/// [`update_at`] in `store`, under the OS user's lock: a command writing what the daemon reads, into
/// the daemon's store rather than this shell's, or the daemon changing
/// the bridge's devices in the store the bridge reads.
pub(crate) fn update_in<S: StoredSet, T>(
    store: &dyn CredentialStore,
    change: impl FnOnce(&mut S) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    update_at(store, &account_lock_path(S::LOCK_FILE, S::GUARDED)?, change)
}

/// Reloads, changes, and saves a set in `store` under the cross-process
/// lock at `lock_path`. The set is saved only when `change` left it
/// otherwise than it loaded, as its JSON says, so a change that changes
/// nothing writes nothing: a set that rewrites itself on load, as a
/// migration would, is not saved by a change that changes nothing else.
fn update_at<S: StoredSet, T>(
    store: &dyn CredentialStore,
    lock_path: &Path,
    change: impl FnOnce(&mut S) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let _lock = lock_account_file(lock_path, S::GUARDED)?;
    let mut set = load::<S>(store)?;
    let loaded = serde_json::to_value(&set)?;
    let result = change(&mut set)?;
    if serde_json::to_value(&set)? != loaded {
        save(&set, store)?;
    }
    Ok(result)
}

/// A credential store and where the cross-process locks of its accounts
/// are: rho's own ([`Self::rho`]), or a test's.
#[derive(Clone)]
pub(crate) struct Accounts {
    store: Arc<dyn CredentialStore>,
    locks: Locks,
}

#[derive(Clone)]
enum Locks {
    /// The OS user's, as `daemon::account_lock_path` finds them.
    Account,
    /// Lock files in a directory of their own.
    #[cfg(test)]
    In(std::path::PathBuf),
}

impl Accounts {
    /// The store rho opened, under the OS user's locks.
    pub(crate) fn rho() -> Self {
        Self::of(Arc::new(UntrackedCredentialStore))
    }

    /// `store`, under the OS user's locks.
    pub(crate) fn of(store: Arc<dyn CredentialStore>) -> Self {
        Self {
            store,
            locks: Locks::Account,
        }
    }

    /// `store`, with its lock files in `locks`.
    #[cfg(test)]
    pub(crate) fn at(store: Arc<dyn CredentialStore>, locks: std::path::PathBuf) -> Self {
        Self {
            store,
            locks: Locks::In(locks),
        }
    }

    /// [`load`] from this store.
    pub(crate) fn load<S: StoredSet>(&self) -> anyhow::Result<S> {
        load(&*self.store)
    }

    /// [`Self::load`] off the async workers, as a server reads a set on
    /// every request so a change another process saved applies.
    pub(crate) async fn load_fresh<S: StoredSet + Send + 'static>(&self) -> anyhow::Result<S> {
        let accounts = self.clone();
        tokio::task::spawn_blocking(move || accounts.load()).await?
    }

    /// [`update_at`] in this store, under its locks.
    pub(crate) fn update<S: StoredSet, T>(
        &self,
        change: impl FnOnce(&mut S) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        match &self.locks {
            Locks::Account => update_in(&*self.store, change),
            #[cfg(test)]
            Locks::In(directory) => update_at(&*self.store, &directory.join(S::LOCK_FILE), change),
        }
    }
}

#[cfg(test)]
#[path = "token_store_tests.rs"]
mod tests;
