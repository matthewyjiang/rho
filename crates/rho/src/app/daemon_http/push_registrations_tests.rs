use pretty_assertions::assert_eq;
use rho_protocol::PushEnvironment;

use super::{live, NewRegistration, NotPaired, PushRegistrations};
use crate::app::daemon_http::tokens::DaemonTokenSet;

fn new(token: &str) -> NewRegistration {
    NewRegistration {
        token: token.to_owned(),
        environment: PushEnvironment::Production,
        key: "k".to_owned(),
        registered_at: 1_800_000_000,
    }
}

/// Each live registration, as (device, push token), in order.
fn pushes(saved: &PushRegistrations, tokens: &DaemonTokenSet) -> Vec<(String, String)> {
    live(saved.clone(), tokens)
        .into_iter()
        .map(|push| (push.device, push.token))
        .collect()
}

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(device, token)| ((*device).to_owned(), (*token).to_owned()))
        .collect()
}

// Covers: a device's registration replaces its own, a push token another
// device holds moves to the registering one rather than reaching both,
// unregistering removes it (only while it still holds a dead token, when
// one is named), and only a paired device registers.
// Owner: daemon_http::push_registrations.
#[test]
fn a_push_token_reaches_one_device() {
    let mut tokens = DaemonTokenSet::default();
    for name in ["phone", "old-phone", "laptop"] {
        tokens.rotate(name).unwrap();
    }
    let mut saved = PushRegistrations::default();
    let moved = [
        saved.register(&tokens, "old-phone", new("apns-1")),
        saved.register(&tokens, "laptop", new("apns-2")),
        saved.register(&tokens, "phone", new("apns-1")),
        saved.register(&tokens, "laptop", new("apns-4")),
        saved.register(&tokens, "stranger", new("apns-5")),
    ];
    assert_eq!(
        moved,
        [
            Ok(None),
            Ok(None),
            Ok(Some("old-phone".to_owned())),
            Ok(None),
            Err(NotPaired("stranger".to_owned())),
        ]
    );
    assert_eq!(
        pushes(&saved, &tokens),
        owned(&[("phone", "apns-1"), ("laptop", "apns-4")])
    );

    assert!(!saved.unregister(&tokens, "laptop", Some("apns-2")));
    assert!(saved.unregister(&tokens, "laptop", Some("apns-4")));
    assert!(!saved.unregister(&tokens, "laptop", None));
    assert!(saved.unregister(&tokens, "phone", None));
    assert_eq!(pushes(&saved, &tokens), owned(&[]));
}

// Covers: a registration holds only while its device holds the token secret
// it registered with: revoking or rotating the device, by any rho, ends it,
// and a device paired again under the same name does not inherit it. A
// token set that a rho predating push rewrote, knowing nothing of push,
// keeps every registration. A miss pushes a question to a device unpaired
// since, or silently stops pushing to one still paired.
// Owner: daemon_http::push_registrations.
#[test]
fn a_registration_holds_while_its_token_does() {
    let mut tokens = DaemonTokenSet::default();
    for name in ["phone", "tablet", "laptop"] {
        tokens.rotate(name).unwrap();
    }
    let mut saved = PushRegistrations::default();
    for (name, token) in [
        ("phone", "apns-1"),
        ("tablet", "apns-2"),
        ("laptop", "apns-3"),
    ] {
        saved.register(&tokens, name, new(token)).unwrap();
    }

    // What a rho that predates push saves: the same records, no more.
    let rewritten: DaemonTokenSet =
        serde_json::from_str(&serde_json::to_string(&tokens).unwrap()).unwrap();
    assert_eq!(pushes(&saved, &rewritten).len(), 3);

    tokens.rotate("phone").unwrap();
    assert!(tokens.revoke("tablet"));
    tokens.rotate("tablet").unwrap();
    assert_eq!(pushes(&saved, &tokens), owned(&[("laptop", "apns-3")]));
    // The next change prunes what no longer holds.
    saved.register(&tokens, "phone", new("apns-4")).unwrap();
    assert_eq!(
        serde_json::to_value(&saved).unwrap()["registrations"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
