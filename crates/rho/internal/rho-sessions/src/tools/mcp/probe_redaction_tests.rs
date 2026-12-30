use pretty_assertions::assert_eq;

use super::*;

// Covers: the end of a server's standard error never shows any part of a
// secret value: every whole value is redacted, two that overlap included,
// before the tail is trimmed, and when the tail was cut inside one, the
// part the cut left is dropped too, while a tail that was not cut, or was
// cut elsewhere, keeps its start.
// Owner: MCP probe redaction.
#[test]
fn a_stderr_tail_shows_no_part_of_a_secret() {
    let served = Served::default();
    for secret in ["sk-0123456789", "foobar", "barBAZ", "line\n"] {
        served.hide(secret, Origin::Secret);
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

// Covers: every value a server is given is hidden, a config value like a
// secret, and a multi-word value's token on its own too, whichever its
// origin; a short config value only where it stands alone, so the same
// digits or word inside a version, an address, a tool name or a longer
// number stay, while one at the end of a sentence is hidden; and a short
// word such as an auth scheme is not hidden on its own.
// Owner: MCP probe redaction.
#[test]
fn every_value_given_is_hidden_and_short_config_values_only_alone() {
    let served = Served::default();
    for (value, origin) in [
        ("literal-value-123", Origin::Config),
        ("Bearer tok_0123456789", Origin::Config),
        ("Bearer sk-secret-0123", Origin::Secret),
        ("1", Origin::Config),
        ("read", Origin::Config),
    ] {
        served.hide(value, origin);
    }
    let cases = [
        (
            "a long config value",
            "key literal-value-123 refused",
            "key [redacted] refused",
        ),
        (
            "a header whole",
            "sent Bearer tok_0123456789",
            "sent [redacted]",
        ),
        (
            "a config header's token alone",
            "token tok_0123456789 expired",
            "token [redacted] expired",
        ),
        (
            "a secret header's token alone",
            "invalid token sk-secret-0123",
            "invalid token [redacted]",
        ),
        (
            "an auth scheme alone",
            "missing Bearer token",
            "missing Bearer token",
        ),
        (
            "short values alone",
            "DEBUG=1 mode=read.",
            "DEBUG=[redacted] mode=[redacted].",
        ),
        (
            "short values inside tokens",
            "v1.10 1.0.0 127.0.0.1:8080 port 8181 read_file v-1",
            "v1.10 1.0.0 127.0.0.1:8080 port 8181 read_file v-1",
        ),
    ];
    for (name, text, expected) in cases {
        assert_eq!(served.redact(text), expected, "{name}");
    }
}
