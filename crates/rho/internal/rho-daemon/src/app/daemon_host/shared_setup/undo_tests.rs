//! What a shared value leaves out, such as a model's sign-in, belongs to
//! this machine: undo must bring it back, and nobody else may see it.

use std::fs;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::{
    tests::{edit, get, id, reset, restarted, store},
    *,
};

pub(super) const MODE: &str = "behavior.permission_mode";
pub(super) const CLASSIFIER: &str = "internal_agents.permission-classifier";
const ADVISOR: &str = "internal_agents.advisor";
/// Not xai's default sign-in, so no setter fills it in.
const OWN: &str = "provider = 'xai'\nmodel = 'grok-4'\nauth = 'xai-oauth'\n";

pub(super) fn model(key: &str, provider: &str, model: &str) -> SettingChange {
    SettingChange::Set {
        key: SettingKey::new(key),
        value: SettingValue::Model(ModelSelection::Rho {
            provider: provider.into(),
            model: model.into(),
        }),
    }
}

fn claude(key: &str) -> SharedValue {
    let mut value = vec![model(key, "anthropic", "claude-sonnet-4-5")];
    if key != CONVERSATION_MODEL {
        value.push(reset(&format!("{key}.reasoning")));
    }
    value
}

/// The permission group with `mode` and its classifier on `chosen`.
pub(super) fn policy(mode: &str, chosen: SettingChange) -> SharedValue {
    let mode = SettingChange::Set {
        key: SettingKey::new(MODE),
        value: SettingValue::Text(mode.into()),
    };
    vec![mode, chosen, reset(&format!("{CLASSIFIER}.reasoning"))]
}

/// A machine that shares `key` as `text` has it and is signed in everywhere.
pub(super) async fn following(home: &TempDir, text: &str, key: &str) -> (SharedStore, SharedItem) {
    fs::write(home.path().join("config.toml"), text).unwrap();
    let mut store = store(home.path());
    store.test_auths = Some(
        ["api-key", "anthropic-api-key", "xai-api-key", "xai-oauth"]
            .map(Into::into)
            .into(),
    );
    let writer = store.start().await.unwrap().writer.unwrap();
    let item = get(&store, key).await;
    let current = item.local.clone().unwrap().value;
    let base = store.set(edit(&writer, &item, current)).await.unwrap();
    assert_eq!(base.status, SharedStatus::Following);
    (store, base)
}

/// Has another machine's change of `base` to `value` arrive.
pub(super) async fn deliver(
    store: &SharedStore,
    base: &SharedItem,
    value: SharedValue,
) -> SharedItem {
    let peer = SharedWriter::new(id(), "peer".into());
    let counts = (base.records.iter())
        .flat_map(|record| record.counts.clone())
        .collect();
    let record = records::stamp(&base.records, peer, base.item.clone(), counts, value).unwrap();
    let writer = store.get().await.unwrap().writer.unwrap();
    store
        .set(SharedSetParams::Deliver { writer, record })
        .await
        .unwrap()
}

/// Has this machine take `value` from another, agreeing where it must.
pub(super) async fn take(store: &SharedStore, key: &str, value: SharedValue) {
    let item = get(store, key).await;
    let mut taken = deliver(store, &item, value).await;
    if taken.status != SharedStatus::Following {
        taken = store.follow(yes(store, taken).await).await.unwrap();
    }
    assert_eq!(taken.status, SharedStatus::Following);
}

async fn yes(store: &SharedStore, item: SharedItem) -> SharedFollowParams {
    let writer = store.get().await.unwrap().writer.unwrap();
    let allows = item.choices[0].allows.clone().unwrap();
    SharedFollowParams::new(writer, item.item, item.records, item.local.unwrap(), allows)
}

/// Undoes on a daemon started again: what stayed as it is, and the file.
/// The same must come of it if that daemon ends before it notes it is done.
async fn undo(store: &SharedStore) -> (Vec<SettingKey>, toml::Table) {
    let state = fs::read(&store.path).unwrap();
    let writer = store.load().unwrap().active.unwrap().writer;
    let mut params = SharedStopParams::new(writer);
    params.undo = true;
    let stop = || async {
        let skipped = restarted(store).stop(params.clone()).await.unwrap();
        (skipped.skipped, file(store))
    };
    let undone = stop().await;
    fs::write(&store.path, state).unwrap();
    assert_eq!(stop().await, undone);
    undone
}

fn file(store: &SharedStore) -> toml::Table {
    let path = store.path.with_file_name("config.toml");
    fs::read_to_string(path).unwrap().parse().unwrap()
}

// Covers: a machine with its own sign-in or spelling of a model could not
// take a shared change, or lost them on undo, or told others of them.
// Owner: shared setup's undo.
#[tokio::test]
async fn undo_restores_the_lines_a_shared_value_leaves_out() {
    let alias = "[model.aliases]\nfast = 'xai/grok-4'\n";
    let plan = |provider, name| policy("plan", model(CLASSIFIER, provider, name));
    for (key, text, value) in [
        (
            CONVERSATION_MODEL,
            format!("[model]\nreasoning = 'high'\n{OWN}"),
            claude(CONVERSATION_MODEL),
        ),
        (
            CONVERSATION_MODEL,
            format!("[model]\nmodel = '@fast'\nauth = 'xai-oauth'\n{alias}"),
            claude(CONVERSATION_MODEL),
        ),
        (ADVISOR, format!("[{ADVISOR}]\n{OWN}"), claude(ADVISOR)),
        (
            ADVISOR,
            format!("[{ADVISOR}]\n{OWN}kind = 'text'\nreasoning = 'low'\n"),
            vec![reset(ADVISOR), reset(&format!("{ADVISOR}.reasoning"))],
        ),
        // Hand-written without a sign-in, which a change of the mode writes.
        (
            MODE,
            format!("[{CLASSIFIER}]\nprovider = 'openai'\nmodel = 'gpt-5.4'\n[behavior]\npermission_mode = 'supervised'\n"),
            plan("openai", "gpt-5.4"),
        ),
    ] {
        let home = TempDir::new().unwrap();
        let (store, base) = following(&home, &text, key).await;
        let before = file(&store);
        let moved = deliver(&store, &base, value).await;
        assert_eq!(moved.status, SharedStatus::Following, "{text}");
        assert_ne!(file(&store), before);
        let told = [
            fs::read_to_string(store.path.with_file_name("config.toml")).unwrap(),
            serde_json::to_string(&store.get().await.unwrap()).unwrap(),
            serde_json::to_string(&super::tests::held(&store)).unwrap(),
        ];
        assert!(told.iter().all(|text| !text.contains("xai-oauth")), "{told:?}");
        assert_eq!(undo(&store).await, (vec![], before), "{text}");
    }
}

// Covers: undo putting an old sign-in back over one made since.
// Owner: shared setup's undo.
#[tokio::test]
async fn undo_keeps_a_sign_in_made_after_the_change() {
    for later_change in [false, true] {
        let home = TempDir::new().unwrap();
        let text = format!("[model]\n{OWN}");
        let (store, base) = following(&home, &text, CONVERSATION_MODEL).await;
        let moved = deliver(&store, &base, claude(CONVERSATION_MODEL)).await;
        assert_eq!(moved.status, SharedStatus::Following);
        // As rho writes it when someone signs in to the default provider.
        let path = home.path().join("config.toml");
        let signed_in = format!(
            "{}auth = 'anthropic-api-key'\n",
            fs::read_to_string(&path).unwrap()
        );
        fs::write(&path, signed_in).unwrap();
        let newer = file(&store);
        let mut skipped = vec![base.item.clone()];
        if later_change {
            let next = vec![model(CONVERSATION_MODEL, "openai", "gpt-5.5")];
            let next = deliver(&store, &moved, next).await;
            assert_eq!(next.status, SharedStatus::Following);
            skipped.clear();
        }
        assert_eq!(undo(&store).await, (skipped, newer));
    }
}

// Covers: the sign-in lost when shared changes lead back to the first model.
// Owner: shared setup's undo.
#[tokio::test]
async fn undo_restores_a_sign_in_after_the_shared_model_came_back() {
    let home = TempDir::new().unwrap();
    let text = format!("[model]\n{OWN}");
    let (store, base) = following(&home, &text, CONVERSATION_MODEL).await;
    let before = file(&store);
    let moved = deliver(&store, &base, claude(CONVERSATION_MODEL)).await;
    let back = vec![model(CONVERSATION_MODEL, "xai", "grok-4")];
    let back = deliver(&store, &moved, back).await;
    assert_eq!(back.status, SharedStatus::Following);
    assert_ne!(file(&store), before);
    assert_eq!(undo(&store).await, (vec![], before));
}

// Covers: undo leaving a machine in Auto because its own classifier takes its
// provider from a conversation model that moved, or that undo has to skip.
// Owner: shared setup's undo.
#[tokio::test]
async fn undo_restores_an_agent_that_takes_its_provider_from_the_conversation() {
    for signed_in_since in [false, true] {
        let home = TempDir::new().unwrap();
        let text = format!("[behavior]\npermission_mode = 'supervised'\n[model]\n{OWN}[{CLASSIFIER}]\nmodel = 'grok-4-mini'\n");
        let (store, _) = following(&home, &text, CONVERSATION_MODEL).await;
        let mut expected = file(&store);
        let auto = policy("auto", model(CLASSIFIER, "openai", "gpt-5.5"));
        let mut skipped = vec![];
        if signed_in_since {
            take(&store, MODE, auto).await;
            take(&store, CONVERSATION_MODEL, claude(CONVERSATION_MODEL)).await;
            let mut newer = file(&store);
            let own = newer["model"].as_table_mut().unwrap();
            own.insert("auth".into(), "anthropic-api-key".into());
            expected["model"] = own.clone().into();
            fs::write(home.path().join("config.toml"), newer.to_string()).unwrap();
            skipped.push(SettingKey::new(CONVERSATION_MODEL));
        } else {
            take(&store, CONVERSATION_MODEL, claude(CONVERSATION_MODEL)).await;
            take(&store, MODE, auto).await;
        }
        assert_eq!(undo(&store).await, (skipped, expected));
    }
}

// Covers: undo handing Auto to a model that another machine picked and a
// person here only took for conversations, or leaving a machine in Bypass to
// avoid that. Owner: shared setup's undo.
#[tokio::test]
async fn undo_never_gives_auto_a_classifier_nobody_agreed_to() {
    for (shared_mode, back_to_auto, later_change) in [
        ("supervised", false, false),
        ("auto", false, false),
        ("auto", false, true),
        ("bypass", true, false),
        ("bypass", true, true),
    ] {
        let home = TempDir::new().unwrap();
        let text = format!("[behavior]\npermission_mode = 'auto'\n[model]\n{OWN}[{CLASSIFIER}]\nreasoning = 'low'\n");
        let (store, base) = following(&home, &text, CONVERSATION_MODEL).await;
        let before = file(&store);
        let shared = policy(shared_mode, model(CLASSIFIER, "openai", "gpt-5.5"));
        take(&store, MODE, shared).await;
        let moved = deliver(&store, &base, claude(CONVERSATION_MODEL)).await;
        assert_eq!(moved.status, SharedStatus::Following);
        let mut expected = file(&store);
        let own = expected["model"].as_table_mut().unwrap();
        own.insert("auth".into(), "anthropic-api-key".into());
        fs::write(home.path().join("config.toml"), expected.to_string()).unwrap();
        let mut skipped = vec![SettingKey::new(CONVERSATION_MODEL)];
        if later_change {
            let next = vec![model(CONVERSATION_MODEL, "openai", "gpt-5.4")];
            take(&store, CONVERSATION_MODEL, next).await;
            skipped.clear();
        }
        if back_to_auto {
            for table in ["behavior", "internal_agents"] {
                expected[table] = before[table].clone();
            }
        } else {
            skipped.push(SettingKey::new(MODE));
        }
        assert_eq!(undo(&store).await, (skipped, expected), "{shared_mode}");
    }
}

// Covers: a daemon that ends around the write of config.toml leaves a state
// that can't be undone. Owner: shared setup's undo.
#[tokio::test]
async fn undo_works_after_a_crash_on_either_side_of_the_write() {
    for written in [false, true] {
        let home = TempDir::new().unwrap();
        let text = format!("[model]\n{OWN}");
        let (store, base) = following(&home, &text, CONVERSATION_MODEL).await;
        let before = file(&store);
        let first = fs::read(&store.path).unwrap();
        let moved = deliver(&store, &base, claude(CONVERSATION_MODEL)).await;
        assert_eq!(moved.status, SharedStatus::Following);
        // The state as it is saved before config.toml is written.
        let applied = serde_json::from_slice::<State>(&first).unwrap();
        let applied = applied.active.unwrap().items.remove(&base.item).unwrap();
        let mut state = store.load().unwrap();
        let items = &mut state.active.as_mut().unwrap().items;
        let item = items.get_mut(&base.item).unwrap();
        item.intent = std::mem::replace(&mut item.applied, applied.applied);
        store.save(&state).unwrap();
        if !written {
            fs::write(home.path().join("config.toml"), &text).unwrap();
        }
        assert_eq!(undo(&store).await, (vec![], before));
    }
}

// Covers: a changed sign-in of the Auto classifier taking effect unseen now
// that undo no longer refuses it. Owner: shared setup's local assessment.
#[tokio::test]
async fn moving_the_classifier_to_another_sign_in_needs_a_yes() {
    let home = TempDir::new().unwrap();
    let text = format!("[behavior]\npermission_mode = 'auto'\n[{CLASSIFIER}]\n{OWN}");
    let (store, base) = following(&home, &text, MODE).await;
    let before = file(&store);
    let value = policy("auto", model(CLASSIFIER, "anthropic", "claude-sonnet-4-5"));
    let waiting = deliver(&store, &base, value).await;
    assert_eq!(waiting.status, SharedStatus::ApprovalRequired);
    assert_eq!(file(&store), before);
    let allows = waiting.choices[0].allows.clone().unwrap();
    let [SharedEffect::Classifier { from, to, .. }] = allows.as_slice() else {
        panic!("unexpected effects {allows:?}");
    };
    let auth = |side: &Option<Box<SharedClassifier>>| side.as_ref().unwrap().auth.clone();
    assert_eq!(
        [auth(from), auth(to)],
        [Some("xai-oauth".into()), Some("anthropic-api-key".into())]
    );
    let agreed = store.follow(yes(&store, waiting).await).await.unwrap();
    assert_eq!(agreed.status, SharedStatus::Following);
    assert_eq!(undo(&store).await, (vec![], before));
}
