use std::{collections::BTreeMap, sync::Arc};

use pretty_assertions::assert_eq;
use rho_providers::credentials::MemoryCredentialStore;

use super::*;

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

// Failure mode: a server reads a secret stored for another server, so a
// server the user added for one service could pick up another's token; or a
// partly stored set connects without the values it lacks.
// Owner layer: MCP secret keying and resolution.
#[tokio::test]
async fn a_server_resolves_only_its_own_stored_secrets() {
    let memory = Arc::new(MemoryCredentialStore::default());
    store(memory.as_ref(), "exa", "EXA_API_KEY", "exa-key").unwrap();
    store(memory.as_ref(), "github", "GITHUB_TOKEN", "github-token").unwrap();
    let memory: Arc<dyn CredentialStore> = memory;

    let cases = [
        (
            "exa",
            names(&["EXA_API_KEY"]),
            StoredSecrets::Ready(BTreeMap::from([(
                "EXA_API_KEY".to_owned(),
                "exa-key".to_owned(),
            )])),
        ),
        (
            "exa",
            names(&["GITHUB_TOKEN", "EXA_API_KEY", "EXA_TEAM"]),
            StoredSecrets::Missing(names(&["GITHUB_TOKEN", "EXA_TEAM"])),
        ),
        ("exa", Vec::new(), StoredSecrets::Ready(BTreeMap::new())),
    ];
    for (identity, wanted, expected) in cases {
        let resolved = resolve(Arc::clone(&memory), identity, &wanted)
            .await
            .unwrap();
        assert_eq!(resolved, expected, "{identity} asking for {wanted:?}");
    }

    assert!(delete(memory.as_ref(), "exa", "EXA_API_KEY").unwrap());
    assert_eq!(
        resolve(memory, "exa", &names(&["EXA_API_KEY"]))
            .await
            .unwrap(),
        StoredSecrets::Missing(names(&["EXA_API_KEY"]))
    );
}

/// A store whose reads say they started, then wait until `release` is
/// dropped, as a keyring that stops answering does.
struct StuckStore {
    entered: tokio::sync::mpsc::UnboundedSender<()>,
    released: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl CredentialStore for StuckStore {
    fn get_secret(
        &self,
        _account: &str,
    ) -> rho_providers::credentials::CredentialResult<Option<String>> {
        let _ = self.entered.send(());
        let _ = self.released.lock().unwrap().recv();
        Ok(None)
    }

    fn set_secret(
        &self,
        _account: &str,
        _secret: &str,
    ) -> rho_providers::credentials::CredentialResult<()> {
        Ok(())
    }

    fn delete_secret(&self, _account: &str) -> rho_providers::credentials::CredentialResult<bool> {
        Ok(false)
    }
}

// Failure mode: a store read that never returns holds the runtime's
// shutdown, so `rho mcp list --connect` reports the timed-out server and
// then never exits.
// Owner layer: MCP secret resolution.
#[test]
fn a_stuck_store_read_does_not_hold_runtime_shutdown() {
    let (release, released) = std::sync::mpsc::channel();
    let (entered, mut reading) = tokio::sync::mpsc::unbounded_channel();
    let store: Arc<dyn CredentialStore> = Arc::new(StuckStore {
        entered,
        released: std::sync::Mutex::new(released),
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    // Drop the resolve once the read is stuck inside the store.
    let wanted = names(&["EXA_API_KEY"]);
    runtime.block_on(async {
        tokio::select! {
            answered = resolve(store, "exa", &wanted) => {
                panic!("the stuck read answered: {answered:?}")
            }
            _ = reading.recv() => {}
        }
    });

    let (dropped, done) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(runtime);
        let _ = dropped.send(());
    });
    let shut_down = done.recv_timeout(std::time::Duration::from_secs(10));
    drop(release);
    assert!(shut_down.is_ok(), "the runtime waited for the stuck read");
}
