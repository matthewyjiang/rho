use std::path::PathBuf;

use agent_client_protocol::v1::schema::{
    PermissionOption, PermissionOptionKind, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
};
use pretty_assertions::assert_eq;

use super::*;

/// What a run of `policy` asks of the agent before its first prompt.
fn asks(
    policy: &DevinAcpPolicy,
) -> (
    Vec<String>,
    AcpProtocol,
    Option<SessionModeId>,
    Vec<SessionConfigChoice>,
) {
    let argv = policy
        .spawn_plan()
        .unwrap()
        .argv
        .into_iter()
        .map(|arg| arg.into_string().unwrap())
        .collect();
    (
        argv,
        policy.protocol(),
        policy.session_mode(),
        policy.session_config(),
    )
}

// Covers: a run spawns `devin acp --cloud` on ACP v2 with no mode to pin,
// sets `devin_version` only when a model was chosen (Devin's own default
// otherwise), admits Bypass alone, naming it, and refuses any permission
// request, as nothing fences one.
// Owner: Devin policy wiring; the driver applying these is covered in the
// daemon's Devin session tests.
#[test]
fn a_run_asks_for_the_cloud_on_v2_and_only_the_chosen_model() {
    let execute = RequestPermissionRequest::new(
        "session",
        ToolCallUpdate::new("call", ToolCallUpdateFields::new().kind(ToolKind::Execute)),
        vec![PermissionOption::new(
            "allow",
            "Allow",
            PermissionOptionKind::AllowOnce,
        )],
    );
    let cloud = vec!["acp".to_owned(), "--cloud".to_owned()];
    for (model, config) in [
        (None, Vec::new()),
        (
            Some("devin-swe21-low"),
            vec![SessionConfigChoice {
                id: "devin_version".into(),
                value: "devin-swe21-low".into(),
            }],
        ),
    ] {
        let mut policy = DevinAcpPolicy::new(
            model.map(str::to_owned),
            PermissionMode::Bypass,
            PathBuf::from("/work"),
        );
        assert_eq!(policy.prepare(Path::new("/run")), Ok(()), "{model:?}");
        assert_eq!(
            (asks(&policy), policy.decide_permission(&execute)),
            (
                (cloud.clone(), AcpProtocol::V2, None, config),
                PermissionDecision::Reject
            ),
            "{model:?}"
        );
    }
    for mode in [
        PermissionMode::Plan,
        PermissionMode::Auto,
        PermissionMode::AllowEdits,
        PermissionMode::Supervised,
    ] {
        let mut policy = DevinAcpPolicy::new(None, mode, PathBuf::from("/work"));
        assert_eq!(
            policy.prepare(Path::new("/run")),
            Err(format!(
                "devin agents run only in Bypass, not {mode}: Devin runs every tool on its own cloud VM and asks no permission, so Rho cannot fence or approve its tool calls"
            )),
        );
    }
}
