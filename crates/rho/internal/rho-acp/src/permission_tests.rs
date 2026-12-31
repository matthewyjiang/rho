use std::sync::atomic::AtomicU64;

use agent_client_protocol::v1::schema::{
    PermissionOptionKind, RequestPermissionOutcome, SelectedPermissionOutcome, SessionId, ToolKind,
};
use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, ApprovalAsk, ApprovalSource, BotAction, BotApproval, BotWork, InputAnswer,
    Operation, PathScope, SessionControlAction,
};

use super::{approval_answer, mode_id, parse_mode_id, permission_request, plan_answer, Card};
use rho_other_agents::permission::PermissionMode;

fn session_id() -> SessionId {
    SessionId::new("session-1")
}

fn write_ask(reason: &str) -> ApprovalAsk {
    ApprovalAsk {
        source: ApprovalSource::BuiltInTool {
            name: "write".into(),
        },
        operation: Operation::WritePath {
            path: "/workspace/file.rs".into(),
            scope: PathScope::Workspace,
        },
        reason: reason.into(),
    }
}

fn selected(option: &str) -> RequestPermissionOutcome {
    RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(option.to_owned()))
}

// Covers: hosts must see the three Rho-backed option ids and kinds, on the
// card of the call that asked, or on a placeholder card that takes its kind
// from the operation
// Owner: acp permission mapper
#[test]
fn permission_request_offers_three_options_on_the_asking_card() {
    let placeholder = permission_request(
        &session_id(),
        &write_ask("edit file"),
        &Card::Placeholder("pending-1".into()),
    );
    let options = placeholder
        .options
        .iter()
        .map(|option| (option.option_id.0.as_ref(), option.kind))
        .collect::<Vec<_>>();
    assert_eq!(
        options,
        [
            ("allow_once", PermissionOptionKind::AllowOnce),
            ("allow_always", PermissionOptionKind::AllowAlways),
            ("reject_once", PermissionOptionKind::RejectOnce),
        ]
    );
    let card = |request: &agent_client_protocol::v1::schema::RequestPermissionRequest| {
        (
            request.tool_call.tool_call_id.0.to_string(),
            request.tool_call.fields.kind,
        )
    };
    assert_eq!(
        card(&placeholder),
        ("pending-1".to_owned(), Some(ToolKind::Edit))
    );
    let call = wire::ToolCallId::new("call-7");
    let known = permission_request(&session_id(), &write_ask("edit file"), &Card::Call(&call));
    assert_eq!(card(&known), ("call-7".to_owned(), None));
}

// Covers: the policy's reason titles the prompt, but a policy that asks
// without one (supervised mode) must not blank the host's card title (v1)
// or its question (v2, which falls back to its default when unset); a reason
// that hides the command, agent's tool call or session it is for, or the bot's
// card on one line
// Owner: acp permission mapper
#[test]
fn approval_reason_titles_the_prompt_only_when_given() {
    let call = wire::ToolCallId::new("call-7");
    for (reason, title) in [("edit file", Some("edit file")), ("", None)] {
        let request = permission_request(&session_id(), &write_ask(reason), &Card::Call(&call));
        assert_eq!(
            request.tool_call.fields.title.as_deref(),
            title,
            "reason {reason:?}"
        );
    }
    let run = Operation::RunProcess {
        program: "bash".into(),
        args: vec!["-lc".into()],
        shell_command: Some("ci".into()),
        cwd: "/workspace".into(),
    };
    let start = Operation::ControlSession {
        action: SessionControlAction::New,
        session: None,
        workspace: "/repo".into(),
        text: Some("say hello".into()),
    };
    let pause = Operation::ControlSession {
        action: SessionControlAction::New,
        session: None,
        workspace: "/repo".into(),
        text: None,
    };
    let tool = Operation::AgentTool {
        title: "touch go".into(),
    };
    let work = BotWork::new("~/shop", "Fix it", wire::PermissionMode::Bypass);
    let bot = Operation::Bot(BotApproval::new(
        BotAction::StartWork(work),
        /*asker*/ None,
    ));
    // What the bot asks is all in its reason, in lines.
    let card = "john asks for work.\nTask:\n    Fix it";
    for (operation, reason, title) in [
        (run, "Every hour", "ci (Every hour)"),
        (
            start,
            "Every hour",
            "new session in /repo (Every hour): say hello",
        ),
        (pause, "Pause it", "act on sessions in /repo (Pause it)"),
        (tool, "This run only", "touch go (This run only)"),
        (bot, card, card),
    ] {
        let ask = ApprovalAsk {
            operation,
            ..write_ask(reason)
        };
        let request = permission_request(&session_id(), &ask, &Card::Call(&call));
        assert_eq!(request.tool_call.fields.title.as_deref(), Some(title));
    }
}

// Covers: two approval prompts without a tool-call id must not share one ACP id
// Owner: acp permission mapper
#[test]
fn missing_tool_call_ids_do_not_reuse_a_placeholder() {
    let counter = AtomicU64::new(0);
    assert_ne!(Card::of(None, &counter), Card::of(None, &counter));
}

// Covers: ACP outcomes must map onto the daemon's answers; a cancelled prompt
// answers nothing, since the turn's cancel withdraws the request
// Owner: acp permission mapper
#[test]
fn outcomes_map_to_daemon_answers() {
    let cases = [
        ("cancelled", RequestPermissionOutcome::Cancelled, None),
        (
            "allow once",
            selected("allow_once"),
            Some(InputAnswer::AllowOnce),
        ),
        (
            "allow always",
            selected("allow_always"),
            Some(InputAnswer::AllowForSession),
        ),
        (
            "reject",
            selected("reject_once"),
            Some(InputAnswer::Deny { reason: None }),
        ),
        (
            "unknown option",
            selected("reject_always"),
            Some(InputAnswer::Deny {
                reason: Some("unknown permission option".into()),
            }),
        ),
    ];
    for (label, outcome, expected) in cases {
        assert_eq!(approval_answer(&outcome), expected, "{label}");
    }
}

// Covers: a picked mode approves the plan into it; anything else keeps
// planning, and a cancelled prompt answers nothing
// Owner: acp permission mapper
#[test]
fn plan_outcomes_approve_a_mode_or_keep_planning() {
    let cases = [
        ("cancelled", RequestPermissionOutcome::Cancelled, None),
        (
            "mode",
            selected("auto"),
            Some(InputAnswer::ApprovePlan {
                mode: wire::PermissionMode::Auto,
                feedback: None,
            }),
        ),
        (
            "keep planning",
            selected("keep_planning"),
            Some(InputAnswer::KeepPlanning { feedback: None }),
        ),
    ];
    for (label, outcome, expected) in cases {
        assert_eq!(plan_answer(&outcome), expected, "{label}");
    }
}

// Covers: advertised ACP mode ids must round-trip onto PermissionMode
// Owner: acp permission mapper
#[test]
fn mode_ids_round_trip_every_permission_mode() {
    for mode in PermissionMode::ALL {
        assert_eq!(parse_mode_id(mode_id(mode).0.as_ref()), Some(mode));
    }
    assert_eq!(parse_mode_id("unknown"), None);
}
