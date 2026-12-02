use std::{collections::BTreeMap, sync::Arc};

use pretty_assertions::assert_eq;
use rho_providers::credentials::{CredentialStore, MemoryCredentialStore};

use super::*;

// Covers: testing a server never changes or leaks the daemon's store: a
// draft that logs in elsewhere sees no saved OAuth tokens, and clearing or
// replacing them through the probe, as a token issued by another
// authorization server does, leaves the saved ones in place, while the probe
// itself reads what it wrote; and a draft's secret values win over
// stored ones without being stored, each kept for redaction, which replaces
// a value holding another one whole.
// Owner: MCP probe credential stores.
#[test]
fn a_probe_reads_through_its_stores_and_leaves_the_daemons_unchanged() {
    let daemon = Arc::new(MemoryCredentialStore::default());
    daemon
        .set_secret("mcp-oauth:linear", "saved-tokens")
        .unwrap();
    daemon
        .set_secret(&account_name("linear", "TOKEN"), "stored-token")
        .unwrap();
    daemon
        .set_secret(&account_name("linear", "OTHER"), "stored-other")
        .unwrap();

    let scratch = ScratchTokens::new(daemon.clone());
    let before = scratch.get_secret("mcp-oauth:linear").unwrap();
    let deleted = scratch.delete_secret("mcp-oauth:linear").unwrap();
    let after_delete = scratch.get_secret("mcp-oauth:linear").unwrap();
    scratch
        .set_secret("mcp-oauth:linear", "draft-tokens")
        .unwrap();
    let after_write = scratch.get_secret_fresh("mcp-oauth:linear").unwrap();

    let served = Served::default();
    let secrets = UnsavedFirst::new(
        "linear",
        BTreeMap::from([("TOKEN".to_owned(), "other".to_owned())]),
        Some(daemon.clone()),
        served.clone(),
    );
    let read = [
        secrets
            .get_secret_fresh(&account_name("linear", "TOKEN"))
            .unwrap(),
        secrets
            .get_secret_fresh(&account_name("linear", "OTHER"))
            .unwrap(),
    ];
    let refused = [
        secrets
            .set_secret(&account_name("linear", "TOKEN"), "x")
            .is_err(),
        secrets
            .delete_secret(&account_name("linear", "TOKEN"))
            .is_err(),
    ];

    assert_eq!(
        (
            (before, deleted, after_delete, after_write),
            read,
            refused,
            served.redact("got other and stored-other"),
            [
                daemon.get_secret("mcp-oauth:linear").unwrap(),
                daemon.get_secret(&account_name("linear", "TOKEN")).unwrap(),
            ],
        ),
        (
            (None, false, None, Some("draft-tokens".to_owned())),
            [Some("other".to_owned()), Some("stored-other".to_owned())],
            [true, true],
            "got [redacted] and [redacted]".to_owned(),
            [
                Some("saved-tokens".to_owned()),
                Some("stored-token".to_owned())
            ],
        )
    );
}

// Covers: the end of a server's standard error never shows any part of a
// secret value: every whole value is redacted, two that overlap included,
// before the tail is trimmed, and when the tail was cut inside one, the
// part the cut left is dropped too, while a tail that was not cut, or was
// cut elsewhere, keeps its start.
// Owner: MCP probe credential stores.
#[test]
fn a_stderr_tail_shows_no_part_of_a_secret() {
    let served = Served::default();
    for secret in ["sk-0123456789", "foobar", "barBAZ", "line\n"] {
        served.keep(&Some(secret.to_owned()));
    }
    let cases = [
        (
            "whole value",
            "auth sk-0123456789 refused\n",
            false,
            Some("auth [redacted] refused"),
        ),
        (
            "cut inside it",
            "6789 refused",
            true,
            Some("[redacted] refused"),
        ),
        ("cut elsewhere", "denied 6789", true, Some("denied 6789")),
        ("not cut", "6789 refused", false, Some("6789 refused")),
        (
            "cut inside one that overlaps another",
            "barBAZ!",
            true,
            Some("[redacted]!"),
        ),
        (
            "overlapping values",
            "x foobarBAZ y",
            false,
            Some("x [redacted] y"),
        ),
        (
            "a value the trim would change",
            "line\n",
            false,
            Some("[redacted]"),
        ),
    ];
    for (name, tail, cut, expected) in cases {
        assert_eq!(
            served.tail_text(tail.as_bytes(), cut).as_deref(),
            expected,
            "{name}"
        );
    }
}

// Covers: a value the server's config gives it, literal or read from an
// environment variable, is hidden like a secret, and a header's token is
// hidden on its own too; a short one, such as a flag, only where it stands
// alone, so the same digits inside a version or a longer word stay.
// Owner: MCP probe credential stores.
#[test]
fn config_values_are_hidden_and_short_ones_only_alone() {
    let served = Served::default();
    served.config([
        "literal-value-123".to_owned(),
        "Bearer tok_0123456789".to_owned(),
        "1".to_owned(),
        "on".to_owned(),
    ]);
    let cases = [
        (
            "a long value",
            "key literal-value-123 refused",
            "key [redacted] refused",
        ),
        (
            "a header whole",
            "sent Bearer tok_0123456789",
            "sent [redacted]",
        ),
        (
            "a header's token alone",
            "token tok_0123456789 expired",
            "token [redacted] expired",
        ),
        (
            "a short value alone",
            "DEBUG=1 mode=on",
            "DEBUG=[redacted] mode=[redacted]",
        ),
        (
            "a short value inside others",
            "v1.10 port 8181 online",
            "v1.10 port 8181 online",
        ),
    ];
    for (name, text, expected) in cases {
        assert_eq!(served.redact(text), expected, "{name}");
    }
}
