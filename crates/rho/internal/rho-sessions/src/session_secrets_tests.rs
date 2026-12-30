use pretty_assertions::assert_eq;
use rho_sdk::tool::ToolTextFilter;
use zeroize::Zeroizing;

use super::{EnvName, EnvNameError, GiveRefused, SessionSecrets};

// Covers: which names may hold a secret: POSIX variable names only, never
// one the loader, the shell, or rho reads, whatever its case.
// Owner: session secrets.
#[test]
fn a_secret_name_is_a_variable_name_nothing_relies_on() {
    let cases = [
        ("EXA_KEY", Ok("EXA_KEY")),
        ("_token2", Ok("_token2")),
        ("", Err(EnvNameError::Empty)),
        ("2FA", Err(EnvNameError::Invalid("2FA".into()))),
        ("EXA-KEY", Err(EnvNameError::Invalid("EXA-KEY".into()))),
        ("KEY=1", Err(EnvNameError::Invalid("KEY=1".into()))),
        ("PATH", Err(EnvNameError::Reserved("PATH".into()))),
        ("path", Err(EnvNameError::Reserved("path".into()))),
        (
            "LD_PRELOAD",
            Err(EnvNameError::Reserved("LD_PRELOAD".into())),
        ),
        (
            "DYLD_INSERT_LIBRARIES",
            Err(EnvNameError::Reserved("DYLD_INSERT_LIBRARIES".into())),
        ),
        ("RHO_HOME", Err(EnvNameError::Reserved("RHO_HOME".into()))),
        ("TMPDIR", Err(EnvNameError::Reserved("TMPDIR".into()))),
    ];
    for (name, expected) in cases {
        assert_eq!(
            EnvName::parse(name).as_ref().map(EnvName::as_str),
            expected.as_ref().map(|name| *name),
            "{name:?}"
        );
    }
}

fn given(secrets: &[(&str, &str)]) -> SessionSecrets {
    let held = SessionSecrets::default();
    for (name, value) in secrets {
        held.give(
            EnvName::parse(name).unwrap(),
            Zeroizing::new((*value).to_owned()),
            held.turn(),
        )
        .unwrap();
    }
    held
}

/// Secrets given in order, by name and value.
type Given = &'static [(&'static str, &'static str)];

// Covers: every value given is masked by name wherever it appears, the
// longest where two start at one place, a mask is never masked again, and
// text without a value is left borrowed.
// Owner: session secrets' tool text filter.
#[test]
fn the_filter_masks_each_value_given_by_its_name() {
    let cases: [(Given, &str, &str); 6] = [
        (&[("K", "abc12345")], "no secret here", "no secret here"),
        (
            &[("K", "abc12345")],
            "K=abc12345 and abc12345",
            "K=[secret K] and [secret K]",
        ),
        (
            &[("SHORT", "abcdefgh"), ("LONG", "abcdefgh1234")],
            "abcdefgh1234 then abcdefgh",
            "[secret LONG] then [secret SHORT]",
        ),
        (
            &[("A", "one-one-one"), ("B", "two-two-two")],
            "two-two-two/one-one-one",
            "[secret B]/[secret A]",
        ),
        // A value inside an earlier mask's text stays as that mask within
        // one pass; text filtered twice, as a nested call's result inside
        // its caller's, may show it masked again, and leaks nothing.
        (
            &[("K", "abc12345"), ("S", "secret K")],
            "abc12345",
            "[secret K]",
        ),
        // The same value under a second name is masked as the newer.
        (
            &[("OLD", "same-value"), ("NEW", "same-value")],
            "same-value",
            "[secret NEW]",
        ),
    ];
    for (secrets, text, expected) in cases {
        let filtered = given(secrets).filter().filter(text);
        assert_eq!(filtered, expected, "{secrets:?} {text:?}");
        assert_eq!(
            matches!(filtered, std::borrow::Cow::Borrowed(_)),
            text == expected,
            "{text:?} borrowed only when unchanged"
        );
    }
}

// Covers: a value given in the turn that asked reaches later processes
// until that turn ends, and the mask outlives it; one given after its turn
// ended, or too short to mask safely, is refused and changes nothing.
// Owner: session secrets.
#[test]
fn a_secret_lives_for_the_turn_that_asked() {
    let secrets = SessionSecrets::default();
    let name = || EnvName::parse("K").unwrap();
    let asked = secrets.turn();
    let short = secrets.give(name(), Zeroizing::new("1234567".into()), asked);
    secrets
        .give(name(), Zeroizing::new("abc12345".into()), asked)
        .unwrap();
    let during = secrets.variables();
    secrets.end_turn();
    let late = secrets.give(name(), Zeroizing::new("late-value".into()), asked);

    assert_eq!(
        (
            short,
            during,
            late,
            secrets.variables(),
            secrets.filter().filter("abc12345 late-value").into_owned(),
        ),
        (
            Err(GiveRefused::TooShort(7)),
            vec![("K".to_owned(), "abc12345".to_owned())],
            Err(GiveRefused::TurnEnded),
            Vec::new(),
            "[secret K] late-value".to_owned(),
        )
    );
}
