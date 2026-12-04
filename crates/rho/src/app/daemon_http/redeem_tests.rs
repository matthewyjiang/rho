use pretty_assertions::assert_eq;

use super::{pair_device, platform, token_name};
use crate::app::daemon_http::{pairing_codes::DeviceName, tokens::DaemonTokenSet};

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
        let name = token_name(device);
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
