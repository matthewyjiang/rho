use pretty_assertions::assert_eq;

use super::*;

// Covers: only a Devin-account login reads as signed in, only the CLI's own
// signed-out line as signed out, and anything else (another kind of login,
// an error) as neither, never a false "signed in" or "not signed in".
// Owner: Devin sign-in probe parsing; spawning devin is not unit tested.
#[test]
fn auth_status_classifies_its_first_line() {
    let cases = [
        ("Logged in (via Devin).", AuthStatus::SignedIn),
        ("Not logged in.", AuthStatus::SignedOut),
        (
            "Not logged in. Run `devin auth login`.",
            AuthStatus::SignedOut,
        ),
        ("Logged in (via Windsurf).", AuthStatus::Unknown),
        ("error: could not reach the API server", AuthStatus::Unknown),
        ("", AuthStatus::Unknown),
    ];
    for (line, expected) in cases {
        assert_eq!(classify_auth_status(line), expected, "{line:?}");
    }
}
