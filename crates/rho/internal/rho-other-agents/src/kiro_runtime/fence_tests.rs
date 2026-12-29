use agent_client_protocol::v1::schema::{
    PermissionOption, PermissionOptionKind, ToolCallUpdate, ToolCallUpdateFields,
};
use pretty_assertions::assert_eq;

use super::*;

fn fence(mode: PermissionMode) -> KiroFence {
    KiroFence::new(mode, Attendance::Attended).expect("test fence is valid")
}

fn request(
    title: &str,
    options: &[(&str, PermissionOptionKind)],
    kiro: Value,
) -> RequestPermissionRequest {
    let options = options
        .iter()
        .map(|(id, kind)| PermissionOption::new(id.to_string(), *id, *kind))
        .collect();
    let mut meta = serde_json::Map::new();
    meta.insert("kiro".into(), kiro);
    RequestPermissionRequest::new(
        "session",
        ToolCallUpdate::new("call", ToolCallUpdateFields::new().title(title)),
        options,
    )
    .meta(meta)
}

// Covers: a mode Kiro cannot be held to, or that needs a person nobody is,
// must be refused before a run rather than run wider than it says.
// Owner: Kiro fence gate; bind, plan and the daemon's mode list only call it.
#[test]
fn only_modes_the_fence_can_hold_are_admitted() {
    use Attendance::{Attended, Unattended};
    use PermissionMode as M;
    let cases = [
        (M::Plan, Attended, Ok(FenceMode::Plan)),
        (M::Plan, Unattended, Ok(FenceMode::Plan)),
        (M::Supervised, Attended, Ok(FenceMode::Supervised)),
        (M::Supervised, Unattended, Err(KiroFenceError::NobodyToAsk)),
        (M::Bypass, Unattended, Ok(FenceMode::Bypass)),
        (
            M::Auto,
            Attended,
            Err(KiroFenceError::ModeUnsupported(M::Auto)),
        ),
        (
            M::AllowEdits,
            Attended,
            Err(KiroFenceError::ModeUnsupported(M::AllowEdits)),
        ),
    ];
    for (mode, attendance, expected) in cases {
        assert_eq!(
            KiroFence::new(mode, attendance).map(|fence| fence.mode),
            expected,
            "{mode} {attendance:?}"
        );
    }
}

// Covers: Supervised asks the person about everything but the exact review
// of a change they already approved, and no mode picks an answer to a
// question of Kiro's.
// Owner: Kiro fence answers; the wire shapes run in the daemon tests.
#[test]
fn requests_are_answered_as_the_mode_says() {
    use PermissionDecision::{AllowOnce, AskPerson, Reject};
    use PermissionOptionKind as K;
    let review = [("accept", K::AllowOnce), ("reject", K::RejectOnce)];
    let tool = [
        ("accept", K::AllowOnce),
        ("always-accept", K::AllowAlways),
        ("reject", K::RejectOnce),
    ];
    let answers = [
        ("call-option-0", K::AllowOnce),
        ("call-option-1", K::AllowOnce),
    ];
    let consent = json!({"consent": {"capability": "fs_write"}});
    let ask = AskPerson(Asking::Tool);
    // Each request with its answers in Plan, Supervised and Bypass.
    let cases = [
        (
            request("Run Command", &tool, consent.clone()),
            [Reject, ask, AllowOnce],
        ),
        (
            request(REVIEW_CHANGES, &review, json!({})),
            [Reject, AllowOnce, AllowOnce],
        ),
        (
            request(REVIEW_CHANGES, &review, consent),
            [Reject, ask, AllowOnce],
        ),
        (
            request(REVIEW_CHANGES, &tool, json!({})),
            [Reject, ask, AllowOnce],
        ),
        (
            request("Which one?", &answers, json!({"askKind": "question"})),
            [Reject, Reject, Reject],
        ),
    ];
    let modes = [
        PermissionMode::Plan,
        PermissionMode::Supervised,
        PermissionMode::Bypass,
    ];
    for (request, expected) in cases {
        assert_eq!(
            modes.map(|mode| fence(mode).decide(&request)),
            expected,
            "{request:?}"
        );
    }
}
