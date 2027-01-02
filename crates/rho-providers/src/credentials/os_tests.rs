use std::{cell::RefCell, collections::BTreeMap};

use super::*;
use crate::provider::{
    provider_descriptor, ProviderAuthKind, CODEX_TOKENS_ACCOUNT, GITHUB_COPILOT_TOKENS_ACCOUNT,
    OPENAI_API_KEY_ACCOUNT,
};

// Covers: keyring account names stay stable so stored credentials remain
// readable after upgrades
// Owner: os credential store
#[test]
fn persisted_keyring_account_names_are_stable() {
    assert_eq!(SERVICE, "rho");
    assert_eq!(OPENAI_API_KEY_ACCOUNT, "provider:openai:api-key");
    // A provider from a file, which says no account of its own.
    let declared = provider_descriptor("anthropic").unwrap().auth_modes[0].auth_kind;
    let ProviderAuthKind::ApiKey { account, .. } = declared else {
        panic!("expected an API key, got {declared:?}");
    };
    assert_eq!(account, "provider:anthropic:api-key");
    assert_eq!(CODEX_TOKENS_ACCOUNT, "provider:openai-codex:tokens");
    assert_eq!(
        GITHUB_COPILOT_TOKENS_ACCOUNT,
        "provider:github-copilot:tokens"
    );
    assert_eq!(
        OsCredentialStore::chunk_manifest_account(CODEX_TOKENS_ACCOUNT),
        "provider:openai-codex:tokens:chunks"
    );
    assert_eq!(
        OsCredentialStore::chunk_account(CODEX_TOKENS_ACCOUNT, 3),
        "provider:openai-codex:tokens:chunk:3"
    );
    assert_eq!(
        OsCredentialStore::chunk_batch_account(CODEX_TOKENS_ACCOUNT, "abc", 3),
        "provider:openai-codex:tokens:chunk:abc:3"
    );
}

#[test]
fn chunk_secret_preserves_unicode_boundaries() {
    let chunks = chunk_secret_with_max("ab🙂cd", 2);

    assert_eq!(chunks, vec!["ab", "🙂", "cd"]);
    assert_eq!(chunks.concat(), "ab🙂cd");
}

#[test]
fn chunk_manifest_supports_legacy_and_current_chunks() {
    assert_eq!(ChunkSet::parse("2").unwrap(), ChunkSet::Legacy { count: 2 });
    assert_eq!(
        ChunkSet::parse("v2:batch:3").unwrap(),
        ChunkSet::Current {
            batch_id: "batch".to_string(),
            count: 3,
        }
    );
}

// Covers: after a login from another process, cached reads (a cached miss or
// a replaced secret) must not hide the keyring's new value.
// Owner: OS credential read cache; the keyring itself is out of scope.
#[test]
fn forgetting_cached_secrets_rereads_misses_and_replaced_secrets() {
    let (missing, replaced) = ("test:forget:missing", "test:forget:replaced");
    OsCredentialStore::remember_secret(missing, None);
    OsCredentialStore::remember_secret(replaced, Some("old".into()));

    OsCredentialStore::forget_cached_secrets();

    assert_eq!(
        (
            OsCredentialStore::cached_secret(missing),
            OsCredentialStore::cached_secret(replaced)
        ),
        (None, None)
    );
}

/// A keyring that runs one write of another process just before a read of
/// `interrupt_at`, as when a reader is between two of its reads.
struct Interleaved {
    entries: RefCell<BTreeMap<String, String>>,
    interrupt_at: String,
    write: RefCell<Option<Writer>>,
}

type Writer = Box<dyn FnOnce(&mut BTreeMap<String, String>)>;

impl Interleaved {
    fn get(&self, account: &str) -> CredentialResult<Option<String>> {
        if account == self.interrupt_at {
            if let Some(write) = self.write.borrow_mut().take() {
                write(&mut self.entries.borrow_mut());
            }
        }
        Ok(self.entries.borrow().get(account).cloned())
    }
}

/// The entries `set_chunked_secret` leaves for `chunks` under `batch_id`:
/// the manifest first, then each chunk.
fn chunked(account: &str, batch_id: &str, chunks: &[&str]) -> Vec<(String, String)> {
    let chunk_set = ChunkSet::Current {
        batch_id: batch_id.to_owned(),
        count: chunks.len(),
    };
    let mut entries = vec![(
        OsCredentialStore::chunk_manifest_account(account),
        chunk_set.manifest(),
    )];
    for (index, chunk) in chunks.iter().enumerate() {
        entries.push((chunk_set.account_name(account, index), (*chunk).to_owned()));
    }
    entries
}

// Covers: a secret another process replaces or deletes while a read is
// between two of its keyring reads reads as the new secret or as none, not
// as damaged or missing, and a chunk missing from the batch the manifest
// still names is still damage. Before, a chunked secret replaced or deleted
// mid-read failed with "missing credential chunk", and one turned from plain
// to chunked mid-read read as none; either made the daemon's WebSocket
// bridge close every connection during `rho daemon token rotate` on Windows.
// Owner: os credential store read
#[test]
fn a_read_racing_a_writer_reads_what_the_writer_left() {
    let account = "test:chunked:torn";
    let old = chunked(account, "old", &["ab", "cd"]);
    let new = chunked(account, "new", &["xy", "zw"]);
    let between_chunks = old[2].0.clone();
    let old_chunks: Vec<String> = old[1..].iter().map(|(name, _)| name.clone()).collect();
    let replace: Writer = {
        let (new, old_chunks) = (new.clone(), old_chunks.clone());
        Box::new(move |entries| {
            entries.extend(new);
            for name in &old_chunks {
                entries.remove(name);
            }
        })
    };
    let delete: Writer = {
        let old = old.clone();
        Box::new(move |entries| {
            for (name, _) in &old {
                entries.remove(name);
            }
        })
    };
    let make_chunked: Writer = {
        let (new, plain) = (new.clone(), account.to_owned());
        Box::new(move |entries| {
            entries.extend(new);
            entries.remove(&plain);
        })
    };
    let mut damaged: BTreeMap<String, String> = old.iter().cloned().collect();
    damaged.remove(&between_chunks);
    let plain = BTreeMap::from([(account.to_owned(), "plain".to_owned())]);
    let cases = [
        Race {
            case: "chunked, replaced mid-read",
            entries: old.iter().cloned().collect(),
            interrupt_at: between_chunks.clone(),
            write: Some(replace),
            expected: Ok(Some("xyzw".to_owned())),
        },
        Race {
            case: "chunked, deleted mid-read",
            entries: old.iter().cloned().collect(),
            interrupt_at: between_chunks.clone(),
            write: Some(delete),
            expected: Ok(None),
        },
        Race {
            case: "plain, made chunked mid-read",
            entries: plain,
            interrupt_at: account.to_owned(),
            write: Some(make_chunked),
            expected: Ok(Some("xyzw".to_owned())),
        },
        Race {
            case: "a chunk lost under the current manifest",
            entries: damaged,
            interrupt_at: between_chunks,
            write: None,
            expected: Err("missing credential chunk 1".to_owned()),
        },
    ];
    for Race {
        case,
        entries,
        interrupt_at,
        write,
        expected,
    } in cases
    {
        let keyring = Interleaved {
            entries: RefCell::new(entries),
            interrupt_at,
            write: RefCell::new(write),
        };
        let read = read_secret(account, |name| keyring.get(name)).map_err(|error| match error {
            CredentialError::InvalidData(message) => message,
            other => panic!("{case}: expected InvalidData, got {other:?}"),
        });
        pretty_assertions::assert_eq!(read, expected, "{case}");
    }
}

/// One row of [`a_read_racing_a_writer_reads_what_the_writer_left`].
struct Race {
    case: &'static str,
    /// The keyring before the read.
    entries: BTreeMap<String, String>,
    /// The account whose read the writer runs just before.
    interrupt_at: String,
    write: Option<Writer>,
    /// The read, or the `InvalidData` message it fails with.
    expected: Result<Option<String>, String>,
}
