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

// Failure mode: a client that sends the code as something other than a
// string gets it quoted back in the error, which it may log.
// Owner layer: rho-protocol's decoding of host calls.
#[test]
fn a_code_of_the_wrong_type_is_not_quoted_back() {
    let params = serde_json::json!({ "login": "l1", "code": 482913 });

    let refused = crate::server_host::HostCall::decode(RUNTIME_LOGIN_CODE, Some(params));

    let error = refused.err().expect("a number is no code");
    assert!(!error.message.contains("482913"), "{}", error.message);
}
