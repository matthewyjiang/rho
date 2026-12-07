use base64::Engine as _;
use pretty_assertions::assert_eq;
use serde_json::json;

use super::{
    AnyPairing, BridgeTokenError, BridgeUrlError, CodePairing, Pairing, PairingCodeError,
    PairingError, PairingIntent,
};
use crate::{DaemonId, PairRequest, PairResponse};

const SECRET: &str = "rho_daemon_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

const CODE: &str = "rho_code_0123456789abcdef0123456789abcdef";

fn pairing(url: &str) -> Pairing {
    Pairing::new(
        url.parse().expect("a bridge URL"),
        SECRET.parse().expect("a bridge token"),
        "devbox",
    )
}

fn code_pairing(url: &str) -> CodePairing {
    CodePairing::new(
        url.parse().expect("a bridge URL"),
        CODE.parse().expect("a pairing code"),
        "devbox",
    )
}

/// A version-1 pairing string around `payload`, as a rho could write it.
fn encoded(payload: serde_json::Value) -> String {
    encoded_as(1, payload)
}

/// A pairing string of `version` around `payload`.
fn encoded_as(version: u32, payload: serde_json::Value) -> String {
    format!(
        "rho_pair_{version}_{}",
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

// Covers: a client that pairs both ways reads a v1 string as the token it
// carries and a v2 string as the code it carries, each surviving a copy;
// a v1-only reader refuses v2 as newer, as it did before v2 existed, and
// both refuse a later version as newer before reading its object.
// Owner: pairing string (pure).
#[test]
fn v1_and_v2_pairing_strings_both_parse() {
    let url = "wss://devbox.example.com/rho/ws";
    let v1 = pairing(url);
    let v2 = code_pairing(url);
    let printed_v2 = v2.to_string();
    assert!(printed_v2.starts_with("rho_pair_2_"), "{printed_v2}");
    let (head, tail) = printed_v2.split_at(printed_v2.len() / 2);
    let v3 = encoded_as(3, json!({"anything": "else"}));
    assert_eq!(
        [
            v1.to_string().parse::<AnyPairing>(),
            format!("{head}\n{tail}").parse::<AnyPairing>(),
            v3.parse::<AnyPairing>(),
        ],
        [
            Ok(AnyPairing::Token(v1)),
            Ok(AnyPairing::Code(v2)),
            Err(PairingError::Newer { version: 3 }),
        ]
    );
    assert_eq!(
        printed_v2.parse::<Pairing>(),
        Err(PairingError::Newer { version: 2 })
    );
}

// Covers: a v2 string whose code is not one the daemon mints is refused
// with its reason, never read as a code to redeem, and one missing a field
// is damaged.
// Owner: pairing string (pure).
#[test]
fn a_v2_pairing_string_with_a_bad_code_is_refused() {
    let with = |code: &str| {
        encoded_as(
            2,
            json!({"url": "ws://100.101.102.103:8766/ws", "code": code, "name": "devbox"}),
        )
    };
    let cases = [
        (
            with(&CODE[..CODE.len() - 1]),
            PairingError::Code(PairingCodeError),
        ),
        (
            with(&CODE.to_uppercase()),
            PairingError::Code(PairingCodeError),
        ),
        (with(SECRET), PairingError::Code(PairingCodeError)),
        (
            encoded_as(
                2,
                json!({"url": "ws://100.101.102.103:8766/ws", "name": "devbox"}),
            ),
            PairingError::Damaged,
        ),
    ];
    for (text, expected) in cases {
        assert_eq!(text.parse::<AnyPairing>(), Err(expected), "{text:?}");
    }
}

// Covers: a link string says it links the daemon it names, and reads back
// so; a device's string, written as before, reads as a device's; a link
// string without the daemon, or a kind this reader does not know, is
// refused rather than read as a device's.
// Owner: pairing string (pure).
#[test]
fn a_link_string_names_its_daemon_and_a_device_string_reads_as_before() {
    let machine = DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").expect("a daemon id");
    let link = code_pairing("ws://100.101.102.103:8766/ws").for_link(machine.clone());
    let with = |extra: serde_json::Value| {
        let mut payload =
            json!({"url": "ws://100.101.102.103:8766/ws", "code": CODE, "name": "devbox"});
        payload
            .as_object_mut()
            .expect("an object")
            .extend(extra.as_object().expect("an object").clone());
        encoded_as(2, payload)
    };
    let cases = [
        (link.to_string(), Ok(PairingIntent::Link { machine })),
        (with(json!({})), Ok(PairingIntent::Device)),
        (with(json!({"kind": "link"})), Err(PairingError::Damaged)),
        (
            with(json!({"kind": "link", "daemon_id": "workstation"})),
            Err(PairingError::Damaged),
        ),
        (
            with(json!({"kind": "teleport", "daemon_id": "x"})),
            Err(PairingError::UnknownKind),
        ),
    ];
    for (text, expected) in cases {
        let read = text.parse::<AnyPairing>().map(|pairing| match pairing {
            AnyPairing::Code(code) => code.intent,
            other => panic!("a code pairing, not {other:?}"),
        });
        assert_eq!(read, expected, "{text:?}");
    }
}

// Covers: a device redeems the code, and a machine links, over HTTP at
// the bridge's own host and port, beside the WebSocket's path, also behind
// a TLS proxy's path, and over TLS exactly when the WebSocket is.
// Owner: pairing string (pure).
#[test]
fn a_code_is_redeemed_beside_the_bridges_websocket() {
    let redeem = |url: &str| code_pairing(url).redeem_url();
    assert_eq!(
        [
            redeem("ws://100.101.102.103:8766/ws"),
            redeem("ws://[fd7a:115c:a1e0::1]:8766/ws"),
            redeem("wss://devbox.example.com/rho/ws"),
            code_pairing("wss://devbox.example.com/rho/ws")
                .url
                .beside("/link/finish"),
        ],
        [
            "http://100.101.102.103:8766/pair",
            "http://[fd7a:115c:a1e0::1]:8766/pair",
            "https://devbox.example.com/rho/pair",
            "https://devbox.example.com/rho/link/finish",
        ]
    );
}

// Covers: logging a pairing, or a redeem's request or answer, never writes
// its secret, token or code.
// Owner: pairing string (pure).
#[test]
fn debug_leaves_the_secret_out() {
    let code = CODE.parse().expect("a pairing code");
    let debug = format!(
        "{:?} {:?} {:?} {:?}",
        pairing("ws://100.101.102.103:8766/ws"),
        code_pairing("ws://100.101.102.103:8766/ws"),
        PairRequest::new(&code, "phone").with_platform("ios"),
        PairResponse::new(SECRET, "phone"),
    );
    assert!(!debug.contains(SECRET), "{debug}");
    assert!(!debug.contains(CODE), "{debug}");
}
