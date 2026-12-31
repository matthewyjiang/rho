use pretty_assertions::assert_eq;

use super::DaemonTokenSet;

// Covers: daemon HTTP tokens rotate cleanly, invalidate prior secrets
// immediately, are minted in the shape a pairing string carries (`rotate`
// fails otherwise), and revoke cleanly.
// Owner: daemon_http::tokens.
#[test]
fn rotate_authenticate_and_revoke_daemon_tokens() {
    let mut set = DaemonTokenSet::default();
    let first = set.rotate("laptop").unwrap();
    assert_eq!(
        set.authenticate(first.secret())
            .map(|record| record.name.as_str()),
        Some("laptop")
    );
    assert_eq!(set.authenticate("rho_daemon_wrong"), None);

    let rotated = set.rotate("laptop").unwrap();
    assert_ne!(first, rotated);
    assert_eq!(set.authenticate(first.secret()), None);
    assert_eq!(
        set.authenticate(rotated.secret())
            .map(|record| record.name.as_str()),
        Some("laptop")
    );
    assert_eq!(set.tokens.len(), 1);

    assert!(set.revoke("laptop"));
    assert!(!set.revoke("laptop"));
    assert_eq!(set.authenticate(rotated.secret()), None);
}

// Covers: invalid token names are refused before mutating the token set.
// Owner: daemon_http::tokens.
#[test]
fn invalid_token_names_are_rejected() {
    let mut set = DaemonTokenSet::default();
    for bad in ["", "has space", "bad/slash", &"a".repeat(65)] {
        assert!(set.rotate(bad).is_err(), "{bad:?}");
    }
    assert!(set.tokens.is_empty());
}

// Covers: a token set saved by an earlier rho, whose records hold only a
// name and a hash, still loads and authenticates, and a rotation stamps
// when the token was paired and clears what was known of its last holder.
// Owner: daemon_http::tokens.
#[test]
fn records_saved_before_devices_load_and_rotation_starts_a_new_record() {
    let mut set = DaemonTokenSet::default();
    let secret = set.rotate_at("laptop", 1_800_000_000).unwrap();
    let saved = serde_json::json!({
        "tokens": [{"name": "laptop", "sha256": crate::app::http_guard::sha256_hex(secret.secret())}]
    });
    let mut old: DaemonTokenSet = serde_json::from_value(saved).unwrap();
    assert_eq!(
        old.authenticate(secret.secret()).map(|token| (
            token.name.as_str(),
            token.paired_at,
            token.last_seen
        )),
        Some(("laptop", None, None))
    );

    old.set_platform("laptop", Some("ios".to_owned()));
    assert!(old.mark_seen(secret.secret(), 1_800_000_100));
    let renewed = old.rotate_at("laptop", 1_800_000_200).unwrap();
    assert!(!old.mark_seen(secret.secret(), 1_800_000_300));
    let record = old.authenticate(renewed.secret()).unwrap();
    assert_eq!(
        (record.platform.clone(), record.paired_at, record.last_seen),
        (None, Some(1_800_000_200), None)
    );
}
