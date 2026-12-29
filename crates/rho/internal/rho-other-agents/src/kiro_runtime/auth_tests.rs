use pretty_assertions::assert_eq;

use super::*;

// Covers: only a failing whoami that says so reads as signed out, so a kind
// of sign-in rho does not know is never called signed out.
// Owner: Kiro sign-in probe parsing; spawning kiro-cli is not unit tested.
#[test]
fn whoami_is_signed_out_only_when_it_fails_and_says_so() {
    let cases = [
        (true, "Logged in with IAM Identity Center", SignIn::In),
        (
            false,
            "error: You are not logged in, please log in with kiro-cli login",
            SignIn::Out,
        ),
        (
            false,
            "Not logged in. Set the KIRO_API_KEY environment variable or run `kiro-cli login` first",
            SignIn::Out,
        ),
        (false, "error: unknown auth method: midway", SignIn::Unknown),
        (false, "", SignIn::Unknown),
        (true, "Not logged in", SignIn::Unknown),
    ];
    for (succeeded, output, expected) in cases {
        assert_eq!(classify(succeeded, output), expected, "{output:?}");
    }
}

// Covers: a refusal for want of a sign-in is told from others Kiro gives the
// same code, by its words or its error type.
// Owner: Kiro sign-in (what a refusal means); how a run reports it is the
// daemon tests'.
#[test]
fn only_a_refusal_that_says_so_wants_a_sign_in() {
    let coded = |code: i32, message: &str, error_type: Option<&str>| {
        let error = agent_client_protocol::Error::new(code, message);
        let error = match error_type {
            Some(name) => error.data(serde_json::json!({ "errorType": name })),
            None => error,
        };
        wants_sign_in(&error)
    };
    let refused = |message: &str, error_type| coded(-32000, message, error_type);
    assert_eq!(
        [
            refused("Authentication required: run kiro-cli login", None),
            refused(
                "Cannot list models",
                Some("ModelRegistryUnauthenticatedError")
            ),
            refused("Sign in to Kiro to continue", None),
            refused("You are not logged in, please log in", None),
            refused("Session not found", None),
            refused("Invalid model", Some("ModelNotFoundError")),
            coded(-32603, "docs server: authentication required", None),
        ],
        [true, true, true, true, false, false, false]
    );
}
