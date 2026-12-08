use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{ContentBlock, Message, ModelIdentity, ModelResponse},
    provider::{ScriptedProvider, ScriptedTurn},
};

use crate::{
    app::session_runtime::{saved_model, test_support::runtime_on, CurrentModel},
    config::Config,
};

// Covers: a handoff's node records the settings the session switches to,
// so a reopen after the node is saved, before the switch saves them,
// restores the model it handed off to rather than the one it left.
// Owner: session runtime handoff.
#[tokio::test]
async fn a_handoff_saved_before_its_switch_reopens_on_the_new_model() {
    let root = tempfile::tempdir().unwrap();
    let config = Config::with_model("test", "outgoing", "api-key");
    let summary = ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
        "summary text".into(),
    )]));
    let outgoing = ScriptedProvider::new(ModelIdentity::new("test", "test", "outgoing"), [summary]);
    let mut runtime = runtime_on(root.path(), &config, Arc::new(outgoing)).await;
    runtime
        .built
        .session
        .replace_history(vec![
            Message::user_text("do the task"),
            Message::assistant_text("done the first part"),
        ])
        .unwrap();
    runtime.save_state().unwrap();
    let incoming = ScriptedProvider::new(ModelIdentity::new("test", "test", "incoming"), []);
    let switch = runtime.switch_to_provider_for_tests(Arc::new(incoming), &config);

    let planned = runtime
        .planned_handoff(&switch)
        .unwrap()
        .expect("a reply to hand off");
    runtime
        .hand_off(planned, &config)
        .await
        .unwrap()
        .expect("the handoff completes");

    let stored = runtime.storage.file().unwrap();
    assert_eq!(
        (
            saved_model(stored),
            stored.handed_off_to().unwrap().and_then(|side| side.model)
        ),
        (
            Some(CurrentModel {
                provider: "test".into(),
                model: "incoming".into(),
                auth: "api-key".into(),
            }),
            Some(rho_protocol::ModelRef {
                provider: "test".into(),
                model: "incoming".into(),
            })
        )
    );
}
