use pretty_assertions::assert_eq;
use rho_sdk::tool::ToolTextFilter;
use zeroize::Zeroizing;

use super::{EnvName, EnvNameError, SessionSecrets};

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
        );
    }
    held
}

// Covers: every value given is masked by name wherever it appears, a value
// holding another is masked whole, and text without one is left borrowed.
// Owner: session secrets' tool text filter.
#[test]
fn the_filter_masks_each_value_given_by_its_name() {
    let cases: [(&[(&str, &str)], &str, &str); 5] = [
        (&[("K", "abc123")], "no secret here", "no secret here"),
        (
            &[("K", "abc123")],
            "K=abc123 and abc123",
            "K=[secret K] and [secret K]",
        ),
        (
            &[("SHORT", "abc"), ("LONG", "abc123")],
            "abc123 then abc",
            "[secret LONG] then [secret SHORT]",
        ),
        (
            &[("A", "one"), ("B", "two")],
            "two/one",
            "[secret B]/[secret A]",
        ),
        // The same value under a second name is masked as the newer.
        (&[("OLD", "same"), ("NEW", "same")], "same", "[secret NEW]"),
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

// Covers: the turn's end takes the secrets out of later processes but keeps
// their values masked.
// Owner: session secrets.
#[test]
fn ending_the_turn_withdraws_the_variables_and_keeps_the_mask() {
    let secrets = given(&[("K", "abc123")]);
    assert_eq!(
        secrets.variables(),
        vec![("K".to_owned(), "abc123".to_owned())]
    );
    assert!(secrets.end_turn());
    assert_eq!(secrets.variables(), Vec::new());
    assert!(!secrets.end_turn());
    assert_eq!(secrets.filter().filter("abc123"), "[secret K]");
}
