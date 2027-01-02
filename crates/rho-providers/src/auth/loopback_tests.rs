use super::*;

#[tokio::test]
async fn generated_callback_target_reaches_the_listener() {
    let listener = bind_ipv4(0).await.unwrap();
    let callback = url::Url::parse(&callback_url(&listener, "/callback").unwrap()).unwrap();
    let connection = TcpStream::connect((callback.host_str().unwrap(), callback.port().unwrap()))
        .await
        .unwrap();
    let (accepted, _) = listener.accept().await.unwrap();

    assert_eq!(
        connection.peer_addr().unwrap(),
        accepted.local_addr().unwrap()
    );
}

// Covers: a sign-in's callback is read from a GET query or a form POST, its
// error keeps the description, and a matching one without a code is an error
// rather than a longer wait
// Owner: loopback callback parser
#[test]
fn sign_in_callback_outcomes() {
    let form_post = "POST /callback HTTP/1.1\r\n\
content-type: application/x-www-form-urlencoded\r\n\
content-length: 19\r\n\
\r\n\
code=ok&state=state";
    let decide = |request| sign_in_decision(request, "/callback", "state");
    for request in ["GET /callback?code=ok&state=state HTTP/1.1", form_post] {
        assert!(
            matches!(decide(request), CallbackDecision::Success(SignInOutcome::Code(code)) if code == "ok"),
            "{request:?}"
        );
    }
    assert!(matches!(
        decide("GET /callback?error=access_denied&error_description=not+allowed&state=state HTTP/1.1"),
        CallbackDecision::Failure(SignInOutcome::Denied(why)) if why == "not allowed"
    ));
    assert!(matches!(
        decide("GET /callback?state=state HTTP/1.1"),
        CallbackDecision::Invalid(MissingCode)
    ));
    assert!(matches!(
        decide("PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"),
        CallbackDecision::Ignored
    ));
}
