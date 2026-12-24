use std::net::SocketAddr;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{header, Request, StatusCode};
use pretty_assertions::assert_eq;

use super::{pair_device, platform, token_name, Redeemer, FALLBACK_NAME, MAX_REDEEMS};
use crate::app::{
    daemon_http::{
        pairing_codes::{DeviceName, PairingCodeSet},
        test_store::CodesStore,
        tokens::{unix_now, DaemonTokenSet},
    },
    http_upgrade::{Drain, InFlight},
    mcp_server::token_store::Accounts,
    server_log::ServerLog,
};

/// Where every test's device redeems from.
const PEER: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 50_000);

/// A `POST /pair` presenting `code`.
fn pairing(code: &str) -> Request<Full<Bytes>> {
    let body = serde_json::json!({"code": code, "device_name": "phone"});
    Request::post("/pair")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(body.to_string())))
        .unwrap()
}

/// A code minted in `accounts` now, for a device that names itself.
fn mint(accounts: &Accounts) -> String {
    accounts
        .update(|codes: &mut PairingCodeSet| codes.mint(DeviceName::FromDevice, unix_now()))
        .unwrap()
        .code
        .secret()
        .to_owned()
}

/// What the redeemer answered: the status and the body.
async fn answer(redeemer: &Redeemer, code: &str) -> (StatusCode, String) {
    let response = redeemer.serve(pairing(code), PEER).await;
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

// Covers: a code that is not `rho_code_` and 32 hex digits is refused
// before the redeem takes the codes' lock or reads them, so a flood of junk
// costs the store nothing.
// Owner: daemon_http::redeem.
#[tokio::test]
async fn a_code_that_does_not_parse_never_reaches_the_store() {
    let (store, accounts, _locks) = CodesStore::accounts();
    let redeemer = Redeemer::new(
        ServerLog::Stderr("test"),
        accounts,
        InFlight::default(),
        std::path::PathBuf::new(),
    );
    let refused = [
        "",
        "rho_code_",
        "rho_code_0000000000000000000000000000000g",
        &"x".repeat(41),
    ];
    for code in refused {
        assert_eq!(
            answer(&redeemer, code).await.0,
            StatusCode::BAD_REQUEST,
            "{code:?}"
        );
    }
    assert_eq!(store.reads_and_writes(), (0, 0));
}

// Covers: a well-formed code that matches nothing, with nothing expired
// to prune, is refused after one read of the codes and no write, while a
// good one is spent: the codes are saved without it.
// Owner: daemon_http::redeem.
#[tokio::test]
async fn a_code_that_matches_nothing_is_not_saved() {
    let (store, accounts, _locks) = CodesStore::accounts();
    let code = mint(&accounts);
    let redeemer = Redeemer::new(
        ServerLog::Stderr("test"),
        accounts,
        InFlight::default(),
        std::path::PathBuf::new(),
    );
    let before = store.reads_and_writes();
    let unknown = answer(&redeemer, "rho_code_00000000000000000000000000000000")
        .await
        .0;
    let after_unknown = store.reads_and_writes();
    let good = answer(&redeemer, &code).await.0;
    assert_eq!(
        (unknown, after_unknown, good, store.reads_and_writes()),
        (
            StatusCode::FORBIDDEN,
            (before.0 + 1, before.1),
            StatusCode::OK,
            (before.0 + 2, before.1 + 1),
        )
    );
}

// Covers: at most MAX_REDEEMS redeems run at once; one more is refused at
// once with `503`, `Retry-After`, and the limit named, and those under way
// still finish once the store answers.
// Owner: daemon_http::redeem.
#[tokio::test]
async fn redeems_past_the_limit_are_refused_naming_it() {
    let (store, accounts, _locks) = CodesStore::accounts();
    let codes: Vec<String> = (0..MAX_REDEEMS).map(|_| mint(&accounts)).collect();
    let redeemer = Redeemer::new(
        ServerLog::Stderr("test"),
        accounts,
        InFlight::default(),
        std::path::PathBuf::new(),
    );
    let held = store.hold();
    // One poll takes a redeem as far as the store, its permit held.
    let mut under_way: Vec<_> = codes
        .iter()
        .map(|code| Box::pin(answer(&redeemer, code)))
        .collect();
    for redeem in &mut under_way {
        assert!(futures_util::poll!(redeem).is_pending());
    }

    let past = redeemer.serve(pairing("rho_code_00000000000000000000000000000000"), PEER);
    let past = tokio::time::timeout(std::time::Duration::from_secs(30), past)
        .await
        .expect("refused at once, not queued");
    let retry_after = past.headers().get(header::RETRY_AFTER).cloned();
    let (status, body) = (
        past.status(),
        past.into_body().collect().await.unwrap().to_bytes(),
    );
    assert_eq!(
        (
            status,
            retry_after.as_ref().map(|value| value.to_str().unwrap())
        ),
        (StatusCode::SERVICE_UNAVAILABLE, Some("1"))
    );
    let named = format!("MAX_REDEEMS ({MAX_REDEEMS})");
    assert!(String::from_utf8_lossy(&body).contains(&named), "{body:?}");

    drop(held);
    for redeem in under_way {
        assert_eq!(redeem.await.0, StatusCode::OK);
    }
}

// Covers: a redeem whose request is dropped, as when its device hangs up,
// still counts as under way until its store work is done, so a stop or an
// upgrade waits for it rather than ending between spending the code and
// saving the device's token.
// Owner: daemon_http::redeem.
#[tokio::test]
async fn a_dropped_redeem_holds_off_a_drain_until_it_is_saved() {
    let (store, accounts, _locks) = CodesStore::accounts();
    let code = mint(&accounts);
    let drain = Drain::new();
    let redeemer = Redeemer::new(
        ServerLog::Stderr("test"),
        accounts.clone(),
        drain.calls(),
        std::path::PathBuf::new(),
    );
    let held = store.hold();
    let mut request = Box::pin(answer(&redeemer, &code));
    assert!(futures_util::poll!(&mut request).is_pending());
    drop(request);

    let settle = drain.settle(std::time::Duration::from_secs(30));
    tokio::pin!(settle);
    assert!(futures_util::poll!(&mut settle).is_pending());
    drop(held);
    assert_eq!(settle.await, 0);
    let tokens: DaemonTokenSet = accounts.load().unwrap();
    assert!(tokens.contains("phone"));
}

// Covers: a device's own name becomes a token name `rho daemon token`
// takes, kept readable rather than refused: separators become one `-`,
// other characters drop, it stays within 64, and a name with nothing left
// gets a fallback.
// Owner: daemon_http::redeem (pure).
#[test]
fn a_device_name_is_made_a_token_name() {
    let long = "a".repeat(80);
    let cases = [
        ("Matthew's iPhone", "Matthews-iPhone"),
        ("  work laptop  ", "work-laptop"),
        ("pixel_9 -- pro.max", "pixel_9-pro-max"),
        ("📱", "device"),
        ("", "device"),
        (long.as_str(), &long[..64]),
    ];
    for (device, expected) in cases {
        let name = token_name(device, FALLBACK_NAME);
        assert_eq!(name, expected, "{device:?}");
        crate::app::http_guard::validate_name("token", &name).unwrap();
    }
}

// Covers: a device naming itself never replaces another's token, taking
// the next free suffix within 64 characters, while a chosen name rotates
// the token it names.
// Owner: daemon_http::redeem (pure).
#[test]
fn only_a_chosen_name_replaces_a_token() {
    let long = "b".repeat(64);
    let mut tokens = DaemonTokenSet::default();
    let first = tokens.rotate("phone").unwrap();
    tokens.rotate("phone-2").unwrap();
    tokens.rotate(&long).unwrap();
    let names: Vec<String> = [
        pair_device(&mut tokens, DeviceName::FromDevice, "phone", None),
        pair_device(&mut tokens, DeviceName::FromDevice, &long, None),
        pair_device(
            &mut tokens,
            DeviceName::chosen("phone".to_owned()).unwrap(),
            "ignored",
            Some("ios".to_owned()),
        ),
    ]
    .into_iter()
    .map(|paired| paired.unwrap().name)
    .collect();
    assert_eq!(
        names,
        [
            "phone-3".to_owned(),
            format!("{}-2", &long[..62]),
            "phone".to_owned()
        ]
    );
    assert!(tokens.authenticate(first.secret()).is_none());
    assert_eq!(tokens.tokens.len(), 5);
}

// Covers: the platform a device reports is cut to a short plain word
// before it reaches the log.
// Owner: daemon_http::redeem (pure).
#[test]
fn a_platform_is_kept_short_and_plain() {
    assert_eq!(
        [
            platform(Some("ios")),
            platform(Some("iOS 26.1\n\u{1b}[31m")),
            platform(Some(&"x".repeat(40))),
            platform(Some("\n")),
            platform(None),
        ],
        [
            Some("ios".to_owned()),
            Some("iOS26.131m".to_owned()),
            Some("x".repeat(32)),
            None,
            None,
        ]
    );
}
