//! What a person is told a restore allows, and that nothing else is done for
//! their yes.

use std::fs;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{
    tests::{edit, get, reset, timeout, TIMEOUT},
    undo_tests::{deliver, following, model, policy, take, CLASSIFIER, MODE},
    *,
};

const SEARCH: &str = "web_search.exa.api_base_url";

/// Another machine's permission group, stricter than most, with the classifier
/// that the machines here have.
fn supervised() -> SharedValue {
    policy("supervised", model(CLASSIFIER, "xai", "grok-4"))
}

/// What `store` says a restore allows, as `loosened to what`.
async fn told(store: &SharedStore) -> Vec<String> {
    let restore = store.get().await.unwrap().restore.unwrap();
    let told = restore.allows.into_iter().map(|effect| match effect {
        SharedEffect::Mode { from, to, .. } => format!("mode {from} to {to}"),
        SharedEffect::Classifier { to, .. } => match to.unwrap().model {
            ModelSelection::Rho { provider, model } => format!("classifier {provider}/{model}"),
            other => panic!("{other:?}"),
        },
        SharedEffect::Endpoint { from, to, .. } => format!("address {from:?} to {to:?}"),
        other => panic!("{other:?}"),
    });
    told.collect()
}

/// Every setting's value here.
async fn settings(store: &SharedStore) -> Vec<(SettingKey, SharedValue)> {
    let setup = store.get().await.unwrap();
    (setup.items().unwrap().iter())
        .map(|item| (item.item.clone(), item.local.clone().unwrap().value))
        .collect()
}

async fn restoring(store: &SharedStore, allows: Option<Vec<SharedEffect>>) -> SharedStopParams {
    let mut params = SharedStopParams::new(store.get().await.unwrap().writer.unwrap());
    params.undo = true;
    params.allows = allows;
    params
}

// Covers: what a restore allows is told as it is: a looser mode, the
// classifier Auto gets back, a search address, and nothing where it puts back
// a stricter mode or a value that allows nothing. Also a classifier that
// changes only with the conversation model. The settings after it are those
// syncing replaced.
// Owner: shared setup's restore.
#[tokio::test]
async fn a_restore_tells_what_it_allows() {
    let mode = |mode: &str| {
        format!("[behavior]\npermission_mode = '{mode}'\n[{CLASSIFIER}]\nprovider = 'xai'\nmodel = 'grok-4'\n")
    };
    let search = "[web_search.exa]\napi_base_url = 'https://search.example'\n";
    let cases = [
        (
            mode("bypass"),
            MODE,
            supervised(),
            vec!["mode supervised to bypass"],
        ),
        (
            mode("auto"),
            MODE,
            policy("supervised", model(CLASSIFIER, "openai", "gpt-5.5")),
            vec!["mode supervised to auto", "classifier xai/grok-4"],
        ),
        (
            mode("auto"),
            MODE,
            policy("auto", model(CLASSIFIER, "openai", "gpt-5.5")),
            vec!["classifier xai/grok-4"],
        ),
        (
            mode("allow_edits"),
            MODE,
            supervised(),
            vec!["mode supervised to allow_edits"],
        ),
        (mode("plan"), MODE, supervised(), vec![]),
        (
            search.to_owned(),
            SEARCH,
            vec![reset(SEARCH)],
            vec!["address None to Some(\"https://search.example\")"],
        ),
        (
            // It takes its provider from the conversation model.
            format!("[behavior]\npermission_mode = 'supervised'\n[model]\nprovider = 'xai'\nmodel = 'grok-4'\n[{CLASSIFIER}]\nmodel = 'grok-4-mini'\n"),
            CONVERSATION_MODEL,
            vec![model(CONVERSATION_MODEL, "anthropic", "claude-sonnet-4-5")],
            vec!["classifier xai/grok-4-mini"],
        ),
        (String::new(), TIMEOUT, timeout(70), vec![]),
    ];
    for (text, key, shared, expected) in cases {
        let home = TempDir::new().unwrap();
        let (store, _) = following(&home, &text, key).await;
        let own = settings(&store).await;
        assert_eq!(told(&store).await, Vec::<String>::new(), "nothing replaced");
        take(&store, key, shared).await;
        assert_eq!(told(&store).await, expected, "{text}");
        assert_ne!(settings(&store).await, own, "{text}");

        let allows = store.get().await.unwrap().restore.unwrap().allows;
        store
            .stop(restoring(&store, Some(allows)).await)
            .await
            .unwrap();
        assert_eq!(settings(&store).await, own, "{text}");
    }
}

// Covers: a restore whose effects changed since a person was told of them
// writes nothing and goes on sharing, also when they were told of none. With
// what they'd be told now it restores, and so it does for an app that doesn't
// say what it told.
// Owner: shared setup's restore.
#[tokio::test]
async fn a_restore_allows_only_what_the_person_was_told() {
    for checks in [true, false] {
        let home = TempDir::new().unwrap();
        let text = format!("[behavior]\npermission_mode = 'bypass'\n[{CLASSIFIER}]\nprovider = 'xai'\nmodel = 'grok-4'\n");
        let (store, mut item) = following(&home, &text, MODE).await;
        let own = settings(&store).await;
        let path = home.path().join("config.toml");
        // Told of nothing first, then that Supervised goes back to Bypass.
        for (mode, told) in [("supervised", 0), ("plan", 1)] {
            let shown = store.get().await.unwrap().restore.unwrap().allows;
            assert_eq!(shown.len(), told);
            // Stricter, so it takes effect unasked.
            let stricter = policy(mode, model(CLASSIFIER, "xai", "grok-4"));
            item = deliver(&store, &item, stricter).await;
            assert_eq!(item.status, SharedStatus::Following);
            let now = store.get().await.unwrap();
            let config = fs::read_to_string(&path).unwrap();

            let refused = store.stop(restoring(&store, Some(shown)).await).await;
            let refused = refused.unwrap_err();
            assert_eq!(refused.error_code(), Some(ErrorCode::ConfigConflict));
            let moved = serde_json::from_value(refused.data.unwrap());
            assert_eq!(moved.ok(), Some(SharedMoved::Allows));
            assert_eq!(fs::read_to_string(&path).unwrap(), config);
            assert_eq!(store.get().await.unwrap(), now);
        }

        let now = store.get().await.unwrap();
        let allows = checks.then(|| now.restore.unwrap().allows);
        store.stop(restoring(&store, allows).await).await.unwrap();
        assert_eq!(settings(&store).await, own);
        assert_eq!(store.get().await.unwrap().writer, None);
    }
}

// Covers: a restore that isn't possible any more, or whose effects can't be
// told, isn't told as one that allows nothing.
// Owner: shared setup's restore.
#[tokio::test]
async fn a_restore_nobody_can_judge_is_not_told() {
    let home = TempDir::new().unwrap();
    let (store, _) = following(&home, "", TIMEOUT).await;
    let mut state = store.load().unwrap();
    let path = home.path().join("config.toml");
    let config = fs::read(&path).unwrap_or_default();
    fs::write(&path, "[").unwrap();
    let broken = store.get().await.unwrap();
    assert_eq!((broken.can_undo, broken.restore), (true, None));
    fs::write(&path, config).unwrap();
    let active = state.active.as_mut().unwrap();
    active.started = 0;
    store.save(&state).unwrap();
    let late = store.get().await.unwrap();
    assert_eq!((late.can_undo, late.restore), (false, None));
}

// Covers: a change for all machines is refused once the value a person here
// saw was kept for this machine, which adds no count to tell it by. One that
// saw it is taken, as is one from an app that doesn't say. Only an edit can
// say so.
// Owner: shared setup's edits.
#[tokio::test]
async fn a_change_for_all_names_the_value_here_it_replaces() {
    let home = TempDir::new().unwrap();
    let store = tests::store(home.path());
    let writer = store.start().await.unwrap().writer.unwrap();
    let seen = get(&store, TIMEOUT).await;
    let local = seen.local.clone().unwrap();
    let keep = SharedOnlyHereParams::new(
        writer.clone(),
        seen.item.clone(),
        Vec::new(),
        local.clone(),
        local.value.clone(),
    );
    let kept = store.only_here(keep).await.unwrap();

    let change = |replaces| SharedSetQuery::new(edit(&writer, &seen, timeout(70)), replaces);
    let refused = store.set(change(seen.local.clone())).await.unwrap_err();
    assert_eq!(refused.error_code(), Some(ErrorCode::ConfigConflict));
    let moved = serde_json::from_value(refused.data.unwrap());
    assert_eq!(moved.ok(), Some(SharedMoved::Local));
    assert_eq!(get(&store, TIMEOUT).await, kept);

    let taken = store.set(change(kept.local.clone())).await.unwrap();
    assert_eq!((taken.records.len(), &taken.local), (1, &kept.local));
    let again = edit(&writer, &taken, timeout(80));
    assert!(store.set(again).await.is_ok(), "nothing named");

    let record = taken.records[0].clone();
    let deliver = SharedSetParams::Deliver { writer, record };
    let refused = store.set(SharedSetQuery::new(deliver, kept.local)).await;
    assert_eq!(
        refused.unwrap_err().error_code(),
        Some(ErrorCode::InvalidParams)
    );
}
