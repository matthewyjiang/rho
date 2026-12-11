use pretty_assertions::assert_eq;

use super::*;

const MCP_URL: &str = "https://mcp.example.com/connect";

// Failure mode: a sign-in asks for every scope the server's metadata lists,
// so a person approving one tool grants mail, payments and files besides, or
// ignores the scopes the config or the server's 401 asked for, or loses the
// refresh token an OpenID-style server issues only for `offline_access`.
// Owner layer: the MCP sign-in's scope choice.
#[test]
fn a_sign_in_asks_for_the_configured_or_challenged_scopes_only() {
    let configured = McpOAuthConfig {
        client_id: None,
        scopes: vec!["memory".into()],
    };
    let none = McpOAuthConfig::default();
    let challenged = r#"Bearer resource_metadata="https://mcp.example.com/.well-known/oauth-protected-resource", scope="read write""#;
    let silent = r#"Bearer resource_metadata="https://mcp.example.com/.well-known/oauth-protected-resource""#;
    let many: Vec<String> = ["memory", "gmail", "stripe"].map(str::to_owned).into();
    let offline: Vec<String> = ["memory", "offline_access"].map(str::to_owned).into();
    let cases = [
        (
            "the config wins",
            &configured,
            Some(challenged),
            Some(&many[..]),
            vec!["memory"],
        ),
        (
            "else the 401's scopes",
            &none,
            Some(challenged),
            None,
            vec!["read", "write"],
        ),
        (
            "a 401 naming none asks for none, whatever the server lists",
            &none,
            Some(silent),
            Some(&offline[..]),
            vec![],
        ),
        ("no 401 asks for none", &none, None, None, vec![]),
        (
            "offline_access joins scopes when the server lists it",
            &configured,
            None,
            Some(&offline[..]),
            vec!["memory", "offline_access"],
        ),
    ];

    for (label, config, challenge, supported, expected) in cases {
        assert_eq!(
            requested_scopes(config, challenge, MCP_URL, supported),
            expected,
            "{label}"
        );
    }
}

// Failure mode: a client names a redirect the authorization server would
// send the code to somewhere other than its own machine's loopback, or to a
// path or query the listener does not check.
// Owner layer: the client redirect parser.
#[test]
fn a_client_redirect_is_a_loopback_callback_and_nothing_else() {
    let accepted = [
        "http://127.0.0.1:4711/oauth/callback",
        "http://[::1]:4711/oauth/callback",
    ];
    let refused = [
        "https://127.0.0.1:4711/oauth/callback",
        "http://localhost:4711/oauth/callback",
        "http://127.0.0.2:4711/oauth/callback",
        "http://192.168.1.5:4711/oauth/callback",
        "http://evil.example:4711/oauth/callback",
        "http://127.0.0.1/oauth/callback",
        "http://127.0.0.1:4711/callback",
        "http://127.0.0.1:4711/oauth/callback?next=x",
        "http://127.0.0.1:4711/oauth/callback#x",
        "http://me@127.0.0.1:4711/oauth/callback",
        "not a url",
    ];

    let parsed = |texts: &[&str]| {
        texts
            .iter()
            .map(|text| (text.to_string(), ClientRedirect::parse(text).is_ok()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        (parsed(&accepted), parsed(&refused)),
        (
            accepted.iter().map(|t| (t.to_string(), true)).collect(),
            refused.iter().map(|t| (t.to_string(), false)).collect(),
        )
    );
}

// Failure mode: a client hands over a redirect forged for another login, or
// one that came back somewhere else, and the daemon exchanges its code.
// Owner layer: the handed-over redirect check.
#[test]
fn a_handed_over_redirect_must_carry_this_logins_address_and_state() {
    let (callback, _receiver) = ClientCallback::new(
        ClientRedirect::parse("http://127.0.0.1:4711/oauth/callback").unwrap(),
        "expected".into(),
    );
    let cases = [
        (
            "http://127.0.0.1:4711/oauth/callback?code=c&state=expected",
            Ok(()),
        ),
        (
            "http://127.0.0.1:4711/oauth/callback?code=c&state=other",
            Err(CallbackMismatch::WrongState),
        ),
        (
            "http://127.0.0.1:4711/oauth/callback?code=c",
            Err(CallbackMismatch::WrongState),
        ),
        (
            "http://127.0.0.1:4711/oauth/callback?state=expected&state=other",
            Err(CallbackMismatch::WrongState),
        ),
        (
            "http://127.0.0.1:4712/oauth/callback?code=c&state=expected",
            Err(CallbackMismatch::Elsewhere),
        ),
        (
            "http://127.0.0.1:4711/elsewhere?code=c&state=expected",
            Err(CallbackMismatch::Elsewhere),
        ),
        (
            "https://evil.example/oauth/callback?code=c&state=expected",
            Err(CallbackMismatch::Elsewhere),
        ),
    ];

    for (url, expected) in cases {
        assert_eq!(callback.check(url), expected, "{url}");
    }
}

// Failure mode: a mismatched redirect ends the login, so a stray or forged
// hand-over denies the person their sign-in, or a second hand-over reaches
// a login that already took one.
// Owner layer: the handed-over redirect check.
#[tokio::test]
async fn only_the_first_matching_redirect_reaches_the_login() {
    let redirect = "http://127.0.0.1:4711/oauth/callback";
    let (mut callback, receiver) =
        ClientCallback::new(ClientRedirect::parse(redirect).unwrap(), "expected".into());
    let right = format!("{redirect}?code=c&state=expected");

    let forged = callback.hand_over(format!("{redirect}?code=c&state=forged"));
    let waiting_after_forgery = callback.waiting();
    callback.hand_over(right.clone()).unwrap();

    assert_eq!(
        (
            forged,
            waiting_after_forgery,
            callback.waiting(),
            receiver.await.ok()
        ),
        (Err(CallbackMismatch::WrongState), true, false, Some(right))
    );
}
