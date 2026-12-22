use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

// Covers: a stored MCP secret and the revision an export of it is checked
// against travel in their wire form, and an export without a revision leaves
// the field out, as an older client's does.
// Owner: protocol wire contract.
#[test]
fn an_export_names_stored_secrets_and_the_revision_they_were_read_at() {
    let recipient = SealRecipient::new(
        SealSuite::X25519HkdfSha256ChaCha20Poly1305,
        "cGs=".into(),
        7,
    );
    let plain = SyncExportParams::new(recipient, vec![SecretItem::mcp_stored("docs", "TOKEN")]);
    let plain_wire = json!({
        "recipient": {
            "suite": "x25519-hkdf-sha256-chacha20poly1305",
            "public_key": "cGs=",
            "expires_at": 7,
        },
        "items": [{"type": "mcp_stored", "server": "docs", "name": "TOKEN"}],
    });
    let mut checked_wire = plain_wire.clone();
    checked_wire["mcp_revision"] = json!("r1");
    let checked = plain.clone().with_mcp_revision(ConfigRevision::new("r1"));

    for (params, wire) in [(plain, plain_wire), (checked, checked_wire)] {
        assert_eq!(serde_json::to_value(&params).unwrap(), wire);
        assert_eq!(
            serde_json::from_value::<SyncExportParams>(wire).unwrap(),
            params
        );
    }
}

// Covers: a sealed bundle and a comparison travel in their wire form: the
// suite's name, the item tag, and the compare states. Reading unknown
// values is `schema_tests`'s.
// Owner: protocol wire contract.
#[test]
fn sync_messages_travel_in_their_wire_form() {
    let item = SecretItem::api_key("openai");
    let sealed = SealedSecrets::new(
        SealSuite::X25519HkdfSha256ChaCha20Poly1305,
        "cGs=".into(),
        vec![item.clone()],
        "ZW5j".into(),
        "Y3Q=".into(),
    );
    let sealed_wire = json!({
        "suite": "x25519-hkdf-sha256-chacha20poly1305",
        "recipient": "cGs=",
        "items": [{"type": "api_key", "auth": "openai"}],
        "encapped_key": "ZW5j",
        "ciphertext": "Y3Q=",
    });
    assert_eq!(serde_json::to_value(&sealed).unwrap(), sealed_wire);
    assert_eq!(
        serde_json::from_value::<SealedSecrets>(sealed_wire).unwrap(),
        sealed
    );

    let compared = SyncCompareResponse::new(vec![
        SecretComparison::new(item.clone(), CompareState::Same),
        SecretComparison::new(item.clone(), CompareState::Differs),
        SecretComparison::new(item.clone(), CompareState::Absent),
    ]);
    let compared_wire = json!({"items": [
        {"item": {"type": "api_key", "auth": "openai"}, "state": "same"},
        {"item": {"type": "api_key", "auth": "openai"}, "state": "differs"},
        {"item": {"type": "api_key", "auth": "openai"}, "state": "absent"},
    ]});
    assert_eq!(serde_json::to_value(&compared).unwrap(), compared_wire);
    assert_eq!(
        serde_json::from_value::<SyncCompareResponse>(compared_wire).unwrap(),
        compared
    );
}
