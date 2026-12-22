use super::*;

// Failure mode: a log line prints the pasted code, which signs in whoever
// uses it first.
// Owner layer: rho-protocol's `Debug` of the params.
#[test]
fn a_pasted_code_stays_out_of_debug_output() {
    let params = RuntimeLoginCodeParams::new(LoginId::new("l1"), "secret-code#state");

    let shown = format!("{params:?}");

    assert!(!shown.contains("secret-code"), "{shown}");
}
