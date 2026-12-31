use std::{fs::OpenOptions, path::PathBuf, sync::Arc};

use pretty_assertions::assert_eq;
use rho_providers::credentials::{CredentialResult, FileCredentialStore};
use tempfile::TempDir;

use super::*;
use crate::app::mcp_server::tokens::{Rotation, TokenSet};

struct ContendedStore {
    store: FileCredentialStore,
    lock_path: PathBuf,
}

impl ContendedStore {
    /// Another descriptor represents an independent command/process.
    fn assert_transaction_locked(&self) {
        let contender = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.lock_path)
            .unwrap();
        // `fs2` reports a held lock as the platform's own contention error.
        assert_eq!(
            fs2::FileExt::try_lock_exclusive(&contender)
                .err()
                .and_then(|error| error.raw_os_error()),
            fs2::lock_contended_error().raw_os_error(),
            "another token writer must be excluded for the whole transaction"
        );
    }
}

impl CredentialStore for ContendedStore {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        self.assert_transaction_locked();
        self.store.get_secret(account)
    }

    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        self.assert_transaction_locked();
        self.store.set_secret(account, secret)
    }

    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        self.store.delete_secret(account)
    }
}

// Covers: another CLI writer cannot read a stale token snapshot while a
// revoke/rotation is in flight, then restore a revoked or replaced secret.
// Owner: MCP token-store transaction (cross-process lock + uncached reload).
#[test]
fn token_updates_exclude_other_writers_from_reload_through_save() {
    let root = TempDir::new().unwrap();
    let store = Arc::new(ContendedStore {
        store: FileCredentialStore::with_rho_home(root.path()).unwrap(),
        lock_path: root.path().join(LOCK_FILE),
    });
    let accounts = Accounts::at(store.clone(), root.path().to_owned());
    // An existing lock file alone is not enough; the transaction must hold it.
    drop(lock_account_file(&store.lock_path, GUARDED).unwrap());
    let rotation = || Rotation {
        access: None,
        workspaces: vec![root.path().to_owned()],
        machines: None,
    };
    let old = accounts
        .update(|tokens: &mut TokenSet| tokens.rotate("compromised", rotation()))
        .unwrap();
    accounts
        .update(|tokens: &mut TokenSet| {
            store.assert_transaction_locked();
            assert!(tokens.revoke("compromised"));
            Ok(())
        })
        .unwrap();
    let new = accounts
        .update(|tokens: &mut TokenSet| {
            store.assert_transaction_locked();
            assert!(tokens.authenticate(&old).is_none());
            tokens.rotate("other", rotation())
        })
        .unwrap();
    let saved = TokenSet::load(&store.store).unwrap();
    assert_eq!(
        (
            saved.authenticate(&old).is_some(),
            saved.authenticate(&new).map(|token| token.name.as_str()),
        ),
        (false, Some("other"))
    );
    // The completed transaction releases the same lock to the next command.
    drop(lock_account_file(&store.lock_path, GUARDED).unwrap());
}

// Covers: the error of a damaged set says which set and where it breaks, and
// quotes no saved value, as serde's own would, since servers log it.
// Owner: token_store.
#[test]
fn a_damaged_set_is_said_without_quoting_it() {
    let store = rho_providers::credentials::MemoryCredentialStore::default();
    store
        .set_secret(TokenSet::ACCOUNT, "{\n\"tokens\": \"sEcret\"}")
        .unwrap();

    let error = load::<TokenSet>(&store).unwrap_err();
    assert!(
        !format!("{error:#} {error:?}").contains("sEcret"),
        "{error:?}"
    );
    let said = error.to_string();
    assert!(
        said.contains(TokenSet::WHAT) && said.contains("line 2"),
        "{said}"
    );
}
