use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_providers::credentials::{
    save_provider_api_key, save_xai_tokens, MemoryCredentialStore, XaiTokens,
};

use crate::{
    app::session_runtime::test_support::idle_runtime,
    config::{AuthOrigin, Config, ConversationModel},
    session::Session as StoredSession,
};

fn signed_in(key: bool, account: bool) -> Arc<MemoryCredentialStore> {
    let store = MemoryCredentialStore::default();
    if key {
        save_provider_api_key(&store, "xai-api-key", "fixture-key").unwrap();
    }
    if account {
        let tokens = XaiTokens {
            access_token: "fixture".into(),
            refresh_token: None,
            expires_at_unix: None,
            id_token: None,
        };
        save_xai_tokens(&store, &tokens).unwrap();
    }
    Arc::new(store)
}

// Covers: a session goes on with the account its file records, still
// inferred, so it moves once that account signs out; a file from before rho
// recorded one stays on the key it ran on. Otherwise a reopen or a fork
// would change what an old conversation bills.
// Owner: session runtime (the account a file keeps).
#[tokio::test]
async fn a_saved_session_keeps_the_account_it_ran_on() {
    let (key, account) = ("xai-api-key", "xai-oauth");
    for (case, recorded, has_key, has_account, expected) in [
        ("on the account", Some(account), true, true, account),
        ("on the key", Some(key), true, true, key),
        ("account signed out", Some(account), true, false, key),
        ("before it was recorded", None, true, true, key),
        ("before, key gone", None, false, true, account),
    ] {
        let root = tempfile::tempdir().unwrap();
        let ran = Config::with_model("test", "model", recorded.unwrap_or("api-key"));
        let mut runtime = idle_runtime(root.path(), &ran).await;
        let id = runtime.session_id().clone();
        match recorded {
            Some(_) => runtime.save_state().unwrap(),
            None => {
                let snapshot = runtime.built.session.snapshot();
                let stored = runtime.stored().unwrap().unwrap();
                stored.save_snapshot(&snapshot, &[]).unwrap();
            }
        }
        drop(runtime);
        let (stored, _) =
            StoredSession::open_by_id_in_root(root.path(), root.path(), id.as_str()).unwrap();

        let mut config = Config::with_model("xai", "grok-4.7", account);
        super::keep(&mut config, &stored, signed_in(has_key, has_account))
            .await
            .unwrap();

        assert_eq!(
            config.conversation_model,
            Some(ConversationModel::new(
                "xai",
                "grok-4.7",
                expected,
                AuthOrigin::Inferred
            )),
            "{case}"
        );
    }
}
