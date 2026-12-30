use pretty_assertions::assert_eq;
use rho_sdk::model::{ContentBlock, Message, ToolCall};

use super::linked_subagents;
use crate::session::tree::SubagentLink;

// Covers: a save links each `agent` call result it writes to the run the
// call started, as the run showed when the call finished, so a replay after
// a restart still names it; a failed call, a call of another tool under an
// id an earlier `agent` call used, and a call whose run the session does
// not know link none.
// Owner: session runtime subagent links of saved rows
#[test]
fn a_save_links_each_agent_result_to_the_run_its_call_started() {
    let root = tempfile::tempdir().unwrap();
    let subagents = crate::app::subagent_manager::SubagentManager::new(
        crate::tools::sdk_registry::test_host(),
        crate::config::Config::default(),
        root.path().join("config.toml"),
        root.path().to_path_buf(),
        crate::app::subagent_pool::SubagentPool::Own,
    );
    subagents.bind_parent_session(
        "session",
        /*storage*/ None,
        crate::session::SessionPersistence::Saved,
    );
    for (run, call) in [
        ("run-ok", "agent-ok"),
        ("run-failed", "agent-failed"),
        ("run-reused", "reused"),
    ] {
        subagents.insert_completed_status_for_test(
            run,
            "session",
            rho_other_agents::subagent::RunStatus {
                state: rho_other_agents::subagent::RunState::Ok,
                title: Some(format!("Title of {run}")),
                ..Default::default()
            },
        );
        subagents.record_starter(run, call);
    }
    let assistant = |calls: &[(&str, &str)]| {
        Message::Assistant(
            calls
                .iter()
                .map(|(id, name)| {
                    ContentBlock::ToolCall(ToolCall::new(
                        (*id).into(),
                        (*name).into(),
                        serde_json::json!({}),
                    ))
                })
                .collect::<Vec<_>>()
                .into(),
        )
    };
    let succeeded =
        |id: &str| Message::ToolResult(rho_sdk::model::ToolResult::succeeded(id, "done").into());
    let earlier = [assistant(&[("reused", "agent")]), succeeded("reused")];
    let turn = [
        Message::user_text("delegate"),
        assistant(&[
            ("agent-ok", "agent"),
            ("agent-failed", "agent"),
            ("reused", "read_file"),
            ("agent-unknown", "agent"),
        ]),
        succeeded("agent-ok"),
        Message::ToolResult(rho_sdk::model::ToolResult::failed("agent-failed", "no").into()),
        succeeded("reused"),
        succeeded("agent-unknown"),
    ];
    let history = [&earlier[..], &turn[..]].concat();

    assert_eq!(
        linked_subagents(&turn[1..], &history, Some(&subagents)),
        vec![(
            1,
            SubagentLink {
                run: "run-ok".into(),
                session: None,
                title: Some("Title of run-ok".into()),
            }
        )]
    );
}
