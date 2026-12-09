//! The runtime's input request events, as session tests play them.

use rho_sdk::{
    ApprovalRequest, CapabilityRequest, CapabilitySource, HostChoice, HostInputId,
    HostInputRequest, HostInputResponse, HostQuestion, PathScope, SelectionMode, ToolCallId,
};

use crate::{
    app::session_runtime::{
        ApprovalId, PlanApprovalId, PlanApprovalRequest, SecretAskId, SessionEvent,
    },
    permission::PermissionMode,
    tools::request_secret::{SecretRequest, SecretTarget},
};

pub(super) fn approval(n: u64) -> SessionEvent {
    SessionEvent::ApprovalRequested {
        id: ApprovalId::nth(n),
        request: ApprovalRequest::new(
            CapabilityRequest::write_path(
                "/workspace/file.rs",
                PathScope::PrimaryWorkspace,
                CapabilitySource::built_in_tool("write"),
            ),
            "edit file",
        ),
    }
}

pub(super) fn approval_withdrawn(n: u64) -> SessionEvent {
    SessionEvent::ApprovalWithdrawn {
        id: ApprovalId::nth(n),
    }
}

pub(super) fn plan(n: u64) -> SessionEvent {
    SessionEvent::PlanApprovalRequested {
        id: PlanApprovalId::nth(n),
        request: PlanApprovalRequest {
            call_id: ToolCallId::from_string("call").unwrap(),
            plan: "the plan".into(),
            targets: vec![PermissionMode::Auto],
        },
    }
}

pub(super) fn plan_withdrawn(n: u64) -> SessionEvent {
    SessionEvent::PlanApprovalWithdrawn {
        id: PlanApprovalId::nth(n),
    }
}

/// `mcp_request_secret` asking for MCP server `probe`'s `TOKEN`.
pub(super) fn secret(n: u64) -> SessionEvent {
    SessionEvent::SecretRequested {
        id: SecretAskId::nth_for_tests(n),
        request: SecretRequest {
            call_id: ToolCallId::from_string("call").unwrap(),
            reason: None,
            target: SecretTarget::McpServer {
                server: "probe".into(),
                name: "TOKEN".into(),
                destination: rho_protocol::SecretDestination::Process {
                    command: "python3".into(),
                    args: vec!["probe.py".into()],
                },
            },
        },
    }
}

pub(super) fn question_id(name: &str) -> HostInputId {
    HostInputId::from_string(name).unwrap()
}

pub(super) fn question(name: &str) -> SessionEvent {
    SessionEvent::QuestionAsked {
        id: question_id(name),
        call_id: None,
        request: questionnaire(),
    }
}

/// A question only the user may answer, as an MCP server's elicitation is.
pub(super) fn elicitation(name: &str) -> SessionEvent {
    SessionEvent::QuestionAsked {
        id: question_id(name),
        call_id: None,
        request: questionnaire().user_only(),
    }
}

/// A question whose agent offers answering `yes` if nobody answers in
/// time, assuming `assumption` when it gives one.
pub(super) fn question_with_fallback(name: &str, assumption: Option<&str>) -> SessionEvent {
    let fallback = HostInputResponse::new().answer("answer", ["yes"]);
    let request = match assumption {
        Some(assumption) => questionnaire().with_timeout_fallback(fallback, assumption),
        None => questionnaire().with_timeout_fallback_without_reason(fallback),
    }
    .unwrap();
    SessionEvent::QuestionAsked {
        id: question_id(name),
        call_id: None,
        request,
    }
}

fn questionnaire() -> HostInputRequest {
    let question = HostQuestion::new(
        "answer",
        "choose",
        vec![HostChoice::new("yes", "yes")],
        SelectionMode::One,
    )
    .unwrap();
    HostInputRequest::questionnaire("ask", vec![question]).unwrap()
}

pub(super) fn question_withdrawn(name: &str) -> SessionEvent {
    SessionEvent::QuestionWithdrawn {
        id: question_id(name),
    }
}
