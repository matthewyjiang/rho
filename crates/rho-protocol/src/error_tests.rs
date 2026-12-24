use pretty_assertions::assert_eq;

use super::*;

/// Codes daemons once sent and no longer do, which a new code may not take:
/// a client of such a build would read it as the old error. Pre-release
/// daemons sent `TurnCancelled` as -32010 until #1728.
const RETIRED: &[i64] = &[-32010];

/// JSON-RPC 2.0's own codes, which `ErrorCode` lists first.
const JSON_RPC: [ErrorCode; 5] = [
    ErrorCode::ParseError,
    ErrorCode::InvalidRequest,
    ErrorCode::MethodNotFound,
    ErrorCode::InvalidParams,
    ErrorCode::InternalError,
];

// Covers: each code a daemon sends decodes back to the variant it came
// from, and a code this crate does not define decodes to none.
// Owner: protocol error codes.
#[test]
fn every_error_code_round_trips_through_its_wire_integer() {
    for &code in ALL {
        assert_eq!(ErrorCode::from_code(code.code()), Some(code), "{code:?}");
    }
    assert_eq!(ErrorCode::from_code(-31999), None);
}

// Covers: rho's own codes stay where concurrent additions merge cleanly:
// in the server range, in name order, and off retired codes (see
// `ErrorCode`'s rule for a new code).
// Owner: protocol error codes.
#[test]
fn rho_error_codes_are_in_name_order_in_the_server_range_and_not_retired() {
    let (json_rpc, rho) = ALL.split_at(JSON_RPC.len());
    assert_eq!(json_rpc, JSON_RPC, "JSON-RPC's own codes come first");
    let rho = rho.to_vec();
    let mut sorted = rho.clone();
    sorted.sort_by_key(|code| code.name());
    assert_eq!(rho, sorted, "rho's codes go in name order");
    for code in rho {
        assert!(
            (-32099..=-32000).contains(&code.code()),
            "{code:?} is {}, outside the server range -32000 to -32099",
            code.code()
        );
        assert!(
            !RETIRED.contains(&code.code()),
            "{code:?} takes retired code {}",
            code.code()
        );
    }
}
