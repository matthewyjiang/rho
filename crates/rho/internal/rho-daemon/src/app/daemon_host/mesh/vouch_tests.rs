use pretty_assertions::assert_eq;
use rho_protocol::{ErrorCode, RpcError, VouchRefusal};

use super::{far_refusal, refused};

// Covers: what a linked machine answers a mint with reaches the client as
// a vouch's typed reason: an older machine, which refuses the call as not
// for linked machines or does not know it, needs rho updated; its own
// refusal passes on as its reason, worded here; a reason only a later rho
// knows, and any other error, pass on as they are, naming the machine.
// Owner: daemon mesh vouching, the vouching side.
#[test]
fn a_linked_machines_refusal_of_a_mint_reaches_the_client_typed() {
    let answered = [
        RpcError::new(ErrorCode::NotForLinkedMachines, "not for linked machines"),
        RpcError::new(ErrorCode::MethodNotFound, "unknown method"),
        refused(VouchRefusal::GrantLowered, "this machine"),
        RpcError::new(ErrorCode::BridgeNotSetUp, "no bridge"),
        later_reason(),
    ];
    let reached: Vec<(Option<VouchRefusal>, i64)> = answered
        .into_iter()
        .map(|error| {
            let reached = far_refusal(error, "mac");
            (VouchRefusal::of(&reached), reached.code)
        })
        .collect();
    assert_eq!(
        reached,
        [
            (
                Some(VouchRefusal::NeedsUpdate),
                ErrorCode::VouchRefused.code()
            ),
            (
                Some(VouchRefusal::NeedsUpdate),
                ErrorCode::VouchRefused.code()
            ),
            (
                Some(VouchRefusal::GrantLowered),
                ErrorCode::VouchRefused.code()
            ),
            (None, ErrorCode::BridgeNotSetUp.code()),
            (Some(VouchRefusal::Unknown), ErrorCode::VouchRefused.code()),
        ]
    );
    assert_eq!(
        far_refusal(later_reason(), "mac"),
        RpcError {
            message: "mac: a reason this rho does not know".to_owned(),
            ..later_reason()
        }
    );
}

/// A refusal of a reason a later rho gives.
fn later_reason() -> RpcError {
    RpcError::new(ErrorCode::VouchRefused, "a reason this rho does not know")
        .with_data(serde_json::json!({"kind": "a_later_reason"}))
}
