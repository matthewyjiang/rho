//! Sets and reverts of a server together with the secrets it reads from the
//! credential store.

use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    ErrorCode, RevertOutcome, RevertedItem, SealRecipient, SyncItem, SyncItemState, SyncItemStatus,
    SyncRevertParams, SyncStatusParams,
};
use rho_providers::credentials::{
    CredentialError, CredentialResult, CredentialStore, MemoryCredentialStore,
};
use serde_json::{json, Value};
use tempfile::TempDir;

use super::*;
use crate::app::daemon_host::sync::{journal::JOURNAL_ACCOUNT, seal_values, test_stores, SUITE};
use rho_atomic_file::meanwhile::strand_next;
use rho_sessions::edit_lock::acquire_edit_lock;

const TOKEN: &str = "mcp-secret:docs:Token";
const OLD_URL: &str = "https://old.example/mcp";
const NEW_URL: &str = "https://new.example/mcp";

/// `docs` at `url`, reading its stored secret `Token`.
fn docs(url: &str) -> Value {
    json!({"transport": "streamable_http", "url": url, "headers_from_secret": ["Token"]})
}

fn put(value: Value) -> McpServerChange {
    McpServerChange::Put {
        identity: "docs".into(),
        value,
        secrets: Vec::new(),
    }
}

/// A store that notes, at each change of `docs`'s secret, which server the
/// file then holds and whether another writer could take the file, and that
/// refuses to store the values in `refused`. With `blocks_file` set, a
/// delete of the secret puts a directory where the file was, so the save
/// after it fails.
struct Watched {
    inner: MemoryCredentialStore,
    config: PathBuf,
    refused: Mutex<Vec<&'static str>>,
    blocks_file: AtomicBool,
    seen: Mutex<Vec<String>>,
}

impl Watched {
    fn note(&self, account: &str, change: &str) {
        if account != TOKEN {
            return;
        }
        let file = std::fs::read_to_string(&self.config).unwrap_or_default();
        let server = if file.contains(NEW_URL) { "new" } else { "old" };
        let lock = match acquire_edit_lock(&self.config) {
            Ok(_) => "unlocked",
            Err(_) => "locked",
        };
        let seen = format!("{change} beside {server}, {lock}");
        self.seen.lock().unwrap().push(seen);
    }
}

impl CredentialStore for Watched {
    fn get_secret(&self, account: &str) -> CredentialResult<Option<String>> {
        self.inner.get_secret(account)
    }

    fn set_secret(&self, account: &str, secret: &str) -> CredentialResult<()> {
        self.note(account, &format!("store {secret}"));
        if account == TOKEN && self.refused.lock().unwrap().contains(&secret) {
            return Err(CredentialError::StoreUnavailable(format!(
                "refused {secret}"
            )));
        }
        self.inner.set_secret(account, secret)
    }

    fn delete_secret(&self, account: &str) -> CredentialResult<bool> {
        self.note(account, "delete");
        if account == TOKEN && self.blocks_file.swap(false, Ordering::SeqCst) {
            std::fs::remove_file(&self.config).unwrap();
            std::fs::create_dir(&self.config).unwrap();
        }
        self.inner.delete_secret(account)
    }
}

/// A target whose `docs` points at [`OLD_URL`] and has `t-old` stored.
struct Target {
    home: TempDir,
    settings: ConfigStore,
    store: Arc<Watched>,
    sync: SecretSync,
    press: SyncId,
}

impl Target {
    fn new() -> Self {
        let home = TempDir::new().unwrap();
        let file = format!(
            "[mcp.servers.docs]\ntransport = \"streamable_http\"\nurl = \"{OLD_URL}\"\nheaders_from_secret = [\"Token\"]\n"
        );
        let settings = test_stores::settings(home.path(), &file);
        let store = Arc::new(Watched {
            inner: MemoryCredentialStore::default(),
            config: home.path().join("config.toml"),
            refused: Mutex::default(),
            blocks_file: AtomicBool::new(false),
            seen: Mutex::default(),
        });
        store.inner.set_secret(TOKEN, "t-old").unwrap();
        Self {
            home,
            settings,
            store: Arc::clone(&store),
            sync: SecretSync::with_stores(store.clone(), store),
            press: SyncId::new("press-1"),
        }
    }

    fn recipient(&self) -> SealRecipient {
        SealRecipient::new(SUITE, self.sync.recipients.issue(Instant::now()), 0)
    }

    async fn set(
        &self,
        changes: Vec<McpServerChange>,
        sealed: Option<SealedSecrets>,
        sync: Option<&SyncId>,
    ) -> Result<McpConfigSetResponse, RpcError> {
        let revision = self.settings.mcp_config().await?.revision;
        let mut params = McpConfigSetParams::new(revision, changes);
        if let Some(sealed) = sealed {
            params = params.with_sealed(sealed);
        }
        if let Some(sync) = sync {
            params = params.with_sync(sync.clone());
        }
        self.sync.set_mcp(params, &self.settings).await
    }

    /// Points `docs` at [`NEW_URL`] with `value` as its secret.
    async fn sync_docs(&self, value: &str) -> Result<McpConfigSetResponse, RpcError> {
        let sealed = seal(&self.recipient(), value);
        self.set(vec![put(docs(NEW_URL))], Some(sealed), Some(&self.press))
            .await
    }

    async fn revert(&self, overwrite: bool) -> RevertOutcome {
        let docs = SyncItem::mcp_server("docs");
        let mut params = SyncRevertParams::new(self.press.clone(), vec![docs.clone()]);
        if overwrite {
            params = params.with_overwrite(vec![docs.clone()]);
        }
        let reverted = self.sync.revert(params, &self.settings).await.unwrap();
        let [RevertedItem { item, outcome, .. }] = &reverted.response.items[..] else {
            panic!("{:?}", reverted.response);
        };
        assert_eq!(item, &docs);
        outcome.clone()
    }

    async fn status(&self) -> Vec<SyncItemStatus> {
        self.sync
            .status(SyncStatusParams::new(self.press.clone()), &self.settings)
            .await
            .unwrap()
            .items
    }

    /// Where `docs` points, and the secret stored for it.
    fn holds(&self) -> (&'static str, Option<String>) {
        let file = std::fs::read_to_string(self.home.path().join("config.toml")).unwrap();
        let url = if file.contains(NEW_URL) {
            NEW_URL
        } else {
            OLD_URL
        };
        (url, self.store.inner.get_secret(TOKEN).unwrap())
    }

    fn journal(&self) -> Option<String> {
        self.store.inner.get_secret(JOURNAL_ACCOUNT).unwrap()
    }

    fn take_seen(&self) -> Vec<String> {
        std::mem::take(&mut *self.store.seen.lock().unwrap())
    }
}

fn seal(recipient: &SealRecipient, value: &str) -> SealedSecrets {
    let item = SecretItem::mcp_stored("docs", "Token");
    seal_values(recipient, vec![item], &[value.to_owned()]).unwrap()
}

fn old() -> (&'static str, Option<String>) {
    (OLD_URL, Some("t-old".into()))
}

fn new() -> (&'static str, Option<String>) {
    (NEW_URL, Some("t-new".into()))
}

// Covers: a secret is never on disk beside a server it was not stored for,
// at any step of a set or its revert, and no other writer of the file gets
// between the steps; the revert leaves the target as it was.
// Owner: stored MCP secrets (`sync/stored.rs`).
#[tokio::test]
async fn a_secret_changes_only_beside_its_own_server() {
    let target = Target::new();

    target.sync_docs("t-new").await.unwrap();
    assert_eq!(target.holds(), new());
    assert_eq!(
        target.take_seen(),
        [
            "delete beside old, locked",
            "store t-new beside new, locked"
        ]
    );

    assert_eq!(
        target.revert(/*overwrite*/ false).await,
        RevertOutcome::Restored
    );
    assert_eq!(target.holds(), old());
    assert_eq!(
        target.take_seen(),
        [
            "delete beside new, locked",
            "store t-old beside old, locked"
        ]
    );
    assert_eq!(target.journal(), None);
}

// Covers: a stored secret with no server put beside it that lists it, or
// with no sync to journal under, is refused before opening, so the same
// recipient still opens the right request; an empty value is refused too.
// None of them writes anything.
// Owner: sync MCP writes (`sync/mcp.rs`).
#[tokio::test]
async fn a_stored_secret_needs_its_server_and_a_sync() {
    let target = Target::new();
    let sealed = seal(&target.recipient(), "t-new");
    let unlisted = json!({"transport": "streamable_http", "url": NEW_URL});
    let other = McpServerChange::Put {
        identity: "other".into(),
        value: docs(NEW_URL),
        secrets: Vec::new(),
    };
    let remove = McpServerChange::Remove {
        identity: "docs".into(),
    };
    let press = Some(&target.press);

    for (why, changes, sync) in [
        ("no sync", vec![put(docs(NEW_URL))], None),
        ("unlisted", vec![put(unlisted)], press),
        ("another server", vec![other], press),
        ("removed after", vec![put(docs(NEW_URL)), remove], press),
        ("no server", Vec::new(), press),
    ] {
        let refused = target.set(changes, Some(sealed.clone()), sync).await;
        assert_eq!(
            refused.err().and_then(|error| error.error_code()),
            Some(ErrorCode::InvalidParams),
            "{why}"
        );
    }
    let empty = target.sync_docs("").await;
    assert_eq!(
        empty.err().and_then(|error| error.error_code()),
        Some(ErrorCode::InvalidParams)
    );
    assert_eq!((target.holds(), target.journal()), (old(), None));

    target
        .set(vec![put(docs(NEW_URL))], Some(sealed), press)
        .await
        .unwrap();
    assert_eq!(target.holds(), new());
}

// Covers: a secret changed or removed on the target since the sync makes
// its server read as changed, and a revert leaves both alone, then puts
// both back once told to overwrite.
// Owner: sync revert (`sync/revert.rs`, `sync/mcp_restore.rs`).
#[tokio::test]
async fn a_revert_leaves_a_server_whose_secret_changed_unless_overwritten() {
    for mine in [Some("t-mine"), None] {
        let target = Target::new();
        target.sync_docs("t-new").await.unwrap();
        match mine {
            Some(mine) => target.store.inner.set_secret(TOKEN, mine).unwrap(),
            None => assert!(target.store.inner.delete_secret(TOKEN).unwrap()),
        }

        assert_eq!(
            target.status().await,
            vec![SyncItemStatus::new(
                SyncItem::mcp_server("docs"),
                SyncItemState::Changed
            )]
        );
        assert_eq!(
            target.revert(/*overwrite*/ false).await,
            RevertOutcome::Changed
        );
        assert_eq!(target.holds(), (NEW_URL, mine.map(str::to_owned)));
        assert_eq!(
            target.revert(/*overwrite*/ true).await,
            RevertOutcome::Restored
        );
        assert_eq!(target.holds(), old());
    }
}

// Covers: a secret the store refuses undoes the whole write, set or revert,
// without quoting the value; the journal is put back only when the old
// secret is, and otherwise stays, as the one place that still holds it.
// Owner: stored MCP secrets (`sync/stored.rs`).
#[tokio::test]
async fn a_refused_secret_takes_the_server_back_with_it() {
    let target = Target::new();
    let refuse = |values: &[&'static str]| *target.store.refused.lock().unwrap() = values.to_vec();

    refuse(&["t-new"]);
    let error = target.sync_docs("t-new").await.unwrap_err();
    assert_eq!(
        error.error_code(),
        Some(ErrorCode::CredentialStoreUnavailable)
    );
    assert!(!error.message.contains("t-new"), "{}", error.message);
    assert_eq!((target.holds(), target.journal()), (old(), None));
    assert_eq!(
        target.take_seen(),
        [
            "delete beside old, locked",
            "store t-new beside new, locked",
            "delete beside new, locked",
            "store t-old beside old, locked",
        ]
    );

    refuse(&["t-new", "t-old"]);
    target.sync_docs("t-new").await.unwrap_err();
    assert_eq!(target.holds(), (OLD_URL, None));
    refuse(&[]);
    assert_eq!(
        target.revert(/*overwrite*/ true).await,
        RevertOutcome::Restored
    );
    assert_eq!(target.holds(), old());

    target.sync_docs("t-new").await.unwrap();
    refuse(&["t-old"]);
    let RevertOutcome::Failed { message } = target.revert(/*overwrite*/ false).await else {
        panic!("the store refuses the old secret");
    };
    assert!(!message.contains("t-old"), "{message}");
    assert_eq!(target.holds(), new());
    refuse(&[]);
    assert_eq!(
        target.revert(/*overwrite*/ false).await,
        RevertOutcome::Restored
    );
    assert_eq!(target.holds(), old());
}

// Covers: a file that cannot be saved puts the deleted secret back, and the
// journal as it was.
// Owner: stored MCP secrets (`sync/stored.rs`).
#[tokio::test]
async fn a_server_that_cannot_be_saved_keeps_its_old_secret() {
    let target = Target::new();
    target.store.blocks_file.store(true, Ordering::SeqCst);

    target.sync_docs("t-new").await.unwrap_err();

    let stored = target.store.inner.get_secret(TOKEN).unwrap();
    assert_eq!((stored.as_deref(), target.journal()), (Some("t-old"), None));
}

/// Adds `text` to the file at `path`, as an editor would.
fn append(path: &Path, text: &str) {
    let file = std::fs::read_to_string(path).unwrap();
    std::fs::write(path, file + text).unwrap();
}

// Covers: a save that fails once the new server is in the file takes that
// server out again before the old secret goes back, and keeps a server
// someone else wrote there meanwhile.
// Owner: stored MCP secrets (`sync/stored.rs`).
#[tokio::test]
async fn a_save_that_fails_late_takes_its_server_out_again() {
    const MINE: &str =
        "\n[mcp.servers.mine]\ntransport = \"streamable_http\"\nurl = \"https://mine.example/mcp\"\n";
    let target = Target::new();
    strand_next(|path| append(path, MINE));

    target.sync_docs("t-new").await.unwrap_err();

    assert_eq!((target.holds(), target.journal()), (old(), None));
    assert_eq!(
        target.take_seen(),
        [
            "delete beside old, locked",
            "store t-old beside old, locked"
        ]
    );
    let file = std::fs::read_to_string(&target.store.config).unwrap();
    assert!(file.ends_with(MINE), "{file}");
}

// Covers: when that server cannot be taken out either, the old secret does
// not go back beside it, and the journal keeps it, so that a revert puts
// both back once the file loads again.
// Owner: stored MCP secrets (`sync/stored.rs`).
#[tokio::test]
async fn an_old_secret_stays_away_from_a_server_that_cannot_be_taken_out() {
    const BROKEN: &str = "\n[mcp";
    let target = Target::new();
    strand_next(|path| append(path, BROKEN));

    target.sync_docs("t-new").await.unwrap_err();

    assert_eq!(target.holds(), (NEW_URL, None));
    assert_eq!(target.take_seen(), ["delete beside old, locked"]);

    let file = std::fs::read_to_string(&target.store.config).unwrap();
    std::fs::write(&target.store.config, file.strip_suffix(BROKEN).unwrap()).unwrap();
    assert_eq!(
        target.revert(/*overwrite*/ true).await,
        RevertOutcome::Restored
    );
    assert_eq!(target.holds(), old());
}

// Covers: a sync that writes a server twice, its secret only the first
// time, still reverts both to what they were before it; and a set without
// the secret leaves the stored one alone, in a journal an earlier daemon
// can read.
// Owner: sync journal (`sync/journal.rs`).
#[tokio::test]
async fn a_set_without_the_secret_leaves_it_and_its_journal() {
    let target = Target::new();
    target
        .set(vec![put(docs(NEW_URL))], None, Some(&target.press))
        .await
        .unwrap();
    assert_eq!(target.holds(), (NEW_URL, Some("t-old".into())));
    let journal: Value = serde_json::from_str(&target.journal().unwrap()).unwrap();
    assert_eq!(
        journal["items"][0]["place"],
        json!({"kind": "mcp_server", "identity": "docs"})
    );

    target.sync_docs("t-new").await.unwrap();
    let mut disabled = docs(NEW_URL);
    disabled["enabled"] = json!(false);
    target
        .set(vec![put(disabled)], None, Some(&target.press))
        .await
        .unwrap();
    assert_eq!(
        target.revert(/*overwrite*/ false).await,
        RevertOutcome::Restored
    );
    assert_eq!((target.holds(), target.journal()), (old(), None));
}
