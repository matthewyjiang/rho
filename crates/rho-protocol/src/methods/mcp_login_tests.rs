use super::*;

// Failure mode: a log line prints the redirect, whose code signs in
// whoever exchanges it first.
// Owner layer: rho-protocol's `Debug` of the completion.
#[test]
fn a_completion_keeps_its_code_out_of_debug_output() {
    let params = McpLoginCompleteParams::new(
        LoginId::new("l1"),
        "http://127.0.0.1:4711/oauth/callback?code=secret-code&state=s",
    );

    let shown = format!("{params:?}");

    assert!(!shown.contains("secret-code"), "{shown}");
}
