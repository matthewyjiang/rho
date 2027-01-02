use pretty_assertions::assert_eq;

use super::{Device, DeviceKind, DevicePairResponse};

// Covers: a pairing answer's debug form leaves out its pairing string, which
// carries the live one-time code, so a client or daemon that logs the answer
// does not log a credential with the daemon's full control.
// Owner: protocol redaction.
#[test]
fn a_pairing_answers_debug_form_hides_its_pairing_string() {
    let response = DevicePairResponse::new("rho_pair_2_eyJjb2RlIjoic2VjcmV0In0", 1_800_000_600);
    assert_eq!(
        format!("{response:?}"),
        "DevicePairResponse { pairing: \"..\", expires_at: 1800000600 }"
    );
}
