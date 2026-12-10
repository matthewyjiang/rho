use pretty_assertions::assert_eq;

use super::*;

// Covers: a client id is parsed, not trusted: a UUID and a token-like name
// pass; empty, too long, or holding a character a log or a path could
// misread is refused, as decoding a request with one is.
// Owner: device join wire types.
#[test]
fn a_client_id_is_letters_digits_dashes_and_underscores_up_to_64() {
    let (longest, too_long) = ("a".repeat(64), "a".repeat(65));
    let cases = [
        ("67e55044-10b1-426f-9247-bb680e5fe0c8", true),
        ("rho_ui-laptop", true),
        (longest.as_str(), true),
        (too_long.as_str(), false),
        ("", false),
        ("has space", false),
        ("../etc", false),
        ("naïve", false),
    ];
    let parsed: Vec<(&str, bool)> = cases
        .iter()
        .map(|(id, _)| (*id, DeviceClientId::new(*id).is_ok()))
        .collect();
    assert_eq!(parsed, cases.to_vec());
    assert!(serde_json::from_value::<DeviceClientId>(serde_json::json!("has space")).is_err());
}
