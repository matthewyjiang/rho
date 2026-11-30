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
