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
// secret value: a whole value is redacted, and when the tail was cut inside
// one, with no line break to start at, the part the cut left is dropped,
// while a tail that was not cut, or was cut elsewhere, keeps its start.
// Owner: MCP probe credential stores.
#[test]
fn a_stderr_tail_shows_no_part_of_a_secret() {
    let served = Served::default();
    served.extend(["sk-0123456789".to_owned()]);
    let cases = [
        (
            "whole value",
            "auth sk-0123456789 refused\n",
            false,
            Some("auth [redacted] refused"),
        ),
        ("cut inside it", "6789 refused", true, Some("refused")),
        ("cut elsewhere", "refused 6789", true, Some("refused 6789")),
        ("not cut", "6789 refused", false, Some("6789 refused")),
        ("only the part", "56789\n", true, None),
    ];
    for (name, tail, cut, expected) in cases {
        assert_eq!(
            served.tail_text(tail.as_bytes(), cut).as_deref(),
            expected,
            "{name}"
        );
    }
}
