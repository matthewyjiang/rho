use base64::Engine as _;
use pretty_assertions::assert_eq;
use serde_json::json;

use super::{BridgeTokenError, BridgeUrlError, Pairing, PairingError};

const SECRET: &str = "rho_daemon_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn pairing(url: &str) -> Pairing {
    Pairing::new(
        url.parse().expect("a bridge URL"),
        SECRET.parse().expect("a bridge token"),
        "devbox",
    )
}

/// A version-1 pairing string around `payload`, as a rho could write it.
fn encoded(payload: serde_json::Value) -> String {
    format!(
        "rho_pair_1_{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&payload).expect("JSON"))
    )
}

// Covers: what setup prints reads back whole in the client, for each shape
// of address it can print, and survives being copied: it is one word of
// URL-safe characters, and line breaks a paste adds are ignored.
// Owner: pairing string (pure).
#[test]
fn a_printed_pairing_string_reads_back_after_a_copy() {
    for url in [
        "ws://100.101.102.103:8766/ws",
        "ws://[fd7a:115c:a1e0::1]:8766/ws",
        "wss://devbox.example.com/rho/ws",
    ] {
        let pairing = pairing(url);
        let printed = pairing.to_string();
        assert!(
            printed
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')),
            "{printed}"
        );
        let (head, tail) = printed.split_at(printed.len() / 2);
        let wrapped = format!("  {head}\n{tail}\r\n");
        assert_eq!(wrapped.parse::<Pairing>(), Ok(pairing), "{url}");
    }
}

// Covers: a later rho's added field does not stop an older client from
// reading the string; only a newer version does, and it says so.
// Owner: pairing string (pure).
#[test]
fn unknown_fields_are_ignored_and_a_newer_version_is_named() {
    let with_extra = encoded(json!({
        "url": "ws://100.101.102.103:8766/ws",
        "token": SECRET,
        "name": "devbox",
        "fingerprint": "later",
    }));
    assert_eq!(
        with_extra.parse::<Pairing>(),
        Ok(pairing("ws://100.101.102.103:8766/ws"))
    );
    let newer = with_extra.replacen("rho_pair_1_", "rho_pair_2_", 1);
    assert_eq!(
        newer.parse::<Pairing>(),
        Err(PairingError::Newer { version: 2 })
    );
}

// Covers: each way a pasted string can be wrong is refused with the reason
// a client shows, never read as a pairing it would connect to.
// Owner: pairing string (pure).
#[test]
fn malformed_pairing_strings_are_refused_with_their_reason() {
    let good = pairing("ws://100.101.102.103:8766/ws").to_string();
    let with =
        |url: &str, token: &str| encoded(json!({"url": url, "token": token, "name": "devbox"}));
    let cases = [
        ("", PairingError::NotPairing),
        (SECRET, PairingError::NotPairing),
        (&good[..good.len() - 7], PairingError::Damaged),
        ("rho_pair_1", PairingError::Damaged),
        ("rho_pair_x_e30", PairingError::Damaged),
        ("rho_pair_0_e30", PairingError::Damaged),
        (
            &good.replacen("rho_pair_1_", "rho_pair_01_", 1),
            PairingError::Damaged,
        ),
        (
            &good.replacen("rho_pair_1_", "rho_pair_+1_", 1),
            PairingError::Damaged,
        ),
        ("rho_pair_1_!!!!", PairingError::Damaged),
        (
            &encoded(json!({"url": "ws://h/ws", "name": "devbox"})),
            PairingError::Damaged,
        ),
        (
            &with("http://100.101.102.103:8766/ws", SECRET),
            PairingError::Url(BridgeUrlError::NotWebSocket),
        ),
        (
            &with("ws://me:pw@100.101.102.103:8766/ws", SECRET),
            PairingError::Url(BridgeUrlError::Credentials),
        ),
        (
            &with("ws://100.101.102.103:8766/ws?token=x", SECRET),
            PairingError::Url(BridgeUrlError::QueryOrFragment),
        ),
        (
            &with("ws://:8766/ws", SECRET),
            PairingError::Url(BridgeUrlError::NotAUrl),
        ),
        (
            &with("devbox:8766", SECRET),
            PairingError::Url(BridgeUrlError::NotWebSocket),
        ),
        (
            &with("ws://100.101.102.103:8766/ws", &SECRET[..SECRET.len() - 1]),
            PairingError::Token(BridgeTokenError),
        ),
        (
            &with(
                "ws://100.101.102.103:8766/ws",
                "rho_mcp_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            ),
            PairingError::Token(BridgeTokenError),
        ),
    ];
    for (text, expected) in cases {
        assert_eq!(text.parse::<Pairing>(), Err(expected), "{text:?}");
    }
}

// Covers: an address without a path gets the bridge's `/ws`, as rho-ui's
// address field does, and a proxy's own path is kept.
// Owner: pairing string (pure).
#[test]
fn a_bridge_url_without_a_path_gets_the_bridge_endpoint() {
    let normal = |text: &str| text.parse::<super::BridgeUrl>().map(|url| url.to_string());
    assert_eq!(
        [
            normal("ws://100.101.102.103:8766"),
            normal("wss://devbox.example.com/rho/ws"),
        ],
        [
            Ok("ws://100.101.102.103:8766/ws".to_owned()),
            Ok("wss://devbox.example.com/rho/ws".to_owned()),
        ]
    );
}

// Covers: logging a pairing never writes its secret.
// Owner: pairing string (pure).
#[test]
fn debug_leaves_the_secret_out() {
    let debug = format!("{:?}", pairing("ws://100.101.102.103:8766/ws"));
    assert!(!debug.contains(SECRET), "{debug}");
}
