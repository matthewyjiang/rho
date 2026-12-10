use pretty_assertions::assert_eq;
use serde_json::{json, Map};

use super::{
    ControlAction, ControlFailureKind, ControlHolder, ControlLimits, ControlMachine,
    SessionControlActParams, SessionControlFailure,
};
use crate::{
    methods::{ClientEnvironment, GrantAccess, GrantWorkspaces, SessionGrant},
    ErrorCode, RpcError,
};

/// A token holder's `wait` call, at depth 1 within `/src`.
fn a_tokens_wait() -> SessionControlActParams {
    SessionControlActParams::new(
        ControlHolder::Token {
            name: "grok".into(),
            machines: Vec::new(),
        },
        SessionGrant {
            depth: 1,
            access: GrantAccess::Read,
            workspaces: GrantWorkspaces::Only(vec!["/src".into()]),
            origin: None,
            max_permission_mode: None,
        },
        ControlLimits::new(10, 3),
        ClientEnvironment::default(),
        ControlAction::Wait,
        Map::from_iter([("session".to_owned(), json!("s"))]),
    )
}

// Covers: an act call reads as the wire names it and back, `check_only`
// left out until set, and a token's machines, each with its folders there,
// left out while it names none; a field it does not know, as a newer front
// end's narrowing field, or a holder or action it does not know, is
// refused rather than read as a wider call.
// Owner: protocol parsing.
#[test]
fn an_act_call_reads_back_what_a_front_end_writes_and_refuses_what_it_does_not_know() {
    let wire = json!({
        "holder": {"kind": "token", "name": "grok"},
        "grant": {"depth": 1, "access": "read", "workspaces": {"only": ["/src"]}},
        "limits": {"max_sessions": 10, "max_depth": 3},
        "environment": {},
        "action": "wait",
        "arguments": {"session": "s"},
    });
    let with = |key: &str, value| {
        let mut wire = wire.clone();
        wire[key] = value;
        wire
    };
    let read = |wire| serde_json::from_value::<SessionControlActParams>(wire).ok();
    let reaching = SessionControlActParams::new(
        ControlHolder::Token {
            name: "grok".into(),
            machines: vec![
                ControlMachine::new("mac", GrantWorkspaces::Only(vec!["/src".into()])),
                ControlMachine::new("lab", GrantWorkspaces::Any),
            ],
        },
        a_tokens_wait().grant,
        ControlLimits::new(10, 3),
        ClientEnvironment::default(),
        ControlAction::Wait,
        Map::from_iter([("session".to_owned(), json!("s"))]),
    );
    let reaching_wire = with(
        "holder",
        json!({"kind": "token", "name": "grok", "machines": [
            {"machine": "mac", "workspaces": {"only": ["/src"]}},
            {"machine": "lab", "workspaces": "any"},
        ]}),
    );

    assert_eq!(
        (
            serde_json::to_value(a_tokens_wait()).unwrap(),
            serde_json::to_value(a_tokens_wait().checking_only()).unwrap(),
            read(wire.clone()),
            serde_json::to_value(&reaching).unwrap(),
            read(reaching_wire.clone()),
            read(with("machines", json!(["mac"]))),
            read(with("holder", json!({"kind": "machine", "name": "mac"}))),
            read(with("action", json!("delete"))),
        ),
        (
            wire.clone(),
            with("check_only", json!(true)),
            Some(a_tokens_wait()),
            reaching_wire,
            Some(reaching),
            None,
            None,
            None,
        )
    );
}

// Covers: a front end reads why an action failed from the error's data,
// a kind a newer daemon names as unknown, and nothing from another code.
// Owner: protocol parsing.
#[test]
fn a_front_end_reads_the_failure_kind_of_a_failed_action() {
    let failed = |data| RpcError::new(ErrorCode::SessionControlFailed, "no").with_data(data);
    assert_eq!(
        [
            SessionControlFailure::of(&failed(json!({"kind": "machine_unavailable"}))),
            SessionControlFailure::of(&failed(json!({"kind": "from_a_newer_daemon"}))),
            SessionControlFailure::of(
                &RpcError::new(ErrorCode::InvalidParams, "no")
                    .with_data(json!({"kind": "refused"}))
            ),
        ],
        [
            Some(SessionControlFailure::new(
                ControlFailureKind::MachineUnavailable
            )),
            Some(SessionControlFailure::new(ControlFailureKind::Unknown)),
            None,
        ]
    );
}
