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

fn registration(token: &str, key: &str) -> super::PushRegistration {
    super::PushRegistration {
        token: token.to_owned(),
        environment: rho_protocol::PushEnvironment::Production,
        key: key.to_owned(),
        registered_at: 1_800_000_000,
    }
}

/// Each device's push token, by name.
fn push_tokens(set: &DaemonTokenSet) -> Vec<(String, Option<String>)> {
    set.tokens
        .iter()
        .map(|token| {
            (
                token.name.clone(),
                token.push.as_ref().map(|push| push.token.clone()),
            )
        })
        .collect()
}

// Covers: a device's registration replaces its own, a push token another
// device holds moves to the registering one rather than reaching both,
// unregistering removes it, and so do revoking and rotating the device's
// token; only a paired device registers.
// Owner: daemon_http::tokens.
#[test]
fn a_push_token_reaches_one_device_and_goes_with_it() {
    let mut set = DaemonTokenSet::default();
    for name in ["phone", "old-phone", "laptop"] {
        set.rotate(name).unwrap();
    }
    let owned = |pairs: &[(&str, Option<&str>)]| -> Vec<(String, Option<String>)> {
        pairs
            .iter()
            .map(|(name, token)| ((*name).to_owned(), token.map(str::to_owned)))
            .collect()
    };
    assert_eq!(
        set.register_push("old-phone", registration("apns-1", "k1"))
            .unwrap(),
        None
    );
    assert_eq!(
        set.register_push("laptop", registration("apns-2", "k2"))
            .unwrap(),
        None
    );
    assert_eq!(
        set.register_push("phone", registration("apns-1", "k3"))
            .unwrap(),
        Some("old-phone".to_owned())
    );
    assert_eq!(
        set.register_push("laptop", registration("apns-4", "k4"))
            .unwrap(),
        None
    );
    assert_eq!(
        push_tokens(&set),
        owned(&[
            ("phone", Some("apns-1")),
            ("old-phone", None),
            ("laptop", Some("apns-4"))
        ])
    );
    assert!(set
        .register_push("stranger", registration("apns-5", "k5"))
        .is_err());

    assert!(set.unregister_push("laptop"));
    assert!(!set.unregister_push("laptop"));
    set.rotate("phone").unwrap();
    assert_eq!(
        push_tokens(&set),
        owned(&[("phone", None), ("old-phone", None), ("laptop", None)])
    );
    set.register_push("old-phone", registration("apns-6", "k6"))
        .unwrap();
    assert!(set.revoke("old-phone"));
    assert_eq!(
        push_tokens(&set),
        owned(&[("phone", None), ("laptop", None)])
    );
}
