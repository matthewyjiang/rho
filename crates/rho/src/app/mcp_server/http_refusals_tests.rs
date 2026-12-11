use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{header, Response, StatusCode};
use pretty_assertions::assert_eq;

use super::{refusal_reason, Admit, Body, Kind, Owner, Windows};

fn kind(token: Option<&str>, status: StatusCode) -> Kind {
    Kind {
        token: token.map(|token| Owner(token.to_owned())),
        status,
    }
}

// Covers: a stuck host's repeats are said once and then counted; another
// token or status is said at once; a window that counted repeats opens the
// next, so a host that keeps on is summed up once a window; and once a
// window counts none, the next refusal is said at once again.
// Owner: the refusal log's rate limit, without a clock.
#[test]
fn a_kind_is_said_once_a_window_and_its_repeats_are_counted() {
    let stuck = kind(Some("grok"), StatusCode::BAD_REQUEST);
    let other_status = kind(Some("grok"), StatusCode::NOT_FOUND);
    let no_token = kind(None, StatusCode::BAD_REQUEST);
    let mut windows = Windows::default();

    let first = [
        windows.admit(&stuck),
        windows.admit(&stuck),
        windows.admit(&other_status),
        windows.admit(&no_token),
        windows.admit(&stuck),
    ];
    let first_close = windows.close(&stuck);
    let in_next_window = windows.admit(&stuck);
    let closes = [windows.close(&stuck), windows.close(&stuck)];
    let after_quiet = windows.admit(&stuck);

    assert_eq!(
        (first, first_close, in_next_window, closes, after_quiet),
        (
            [
                Admit::Say,
                Admit::Count,
                Admit::Say,
                Admit::Say,
                Admit::Count
            ],
            2,
            Admit::Count,
            [1, 0],
            Admit::Say,
        )
    );
}

fn response(status: StatusCode, content_type: Option<&str>, body: &str) -> Response<Body> {
    let mut response = Response::new(Full::new(Bytes::from(body.to_owned())).boxed());
    *response.status_mut() = status;
    if let Some(content_type) = content_type {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            header::HeaderValue::from_str(content_type).unwrap(),
        );
    }
    response
}

// Covers: a refusal's short plain text is its reason and still reaches the
// host whole; a JSON-RPC error and a success are not refusals; a 415, whose
// rmcp text quotes the request body's parse error, and a long text give
// only the status's reason, so no request body reaches the log.
// Owner: what the refusal log reads of an answer.
#[tokio::test]
async fn a_refusal_reason_is_its_short_text_and_never_the_request_body() {
    let json_error = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32600,"message":"m"}}"#;
    let parse_error = "fail to deserialize request body unknown variant `secret`";
    let long = "x".repeat(200);
    let cases = [
        (
            StatusCode::BAD_REQUEST,
            None,
            "Bad Request: Session ID is required",
        ),
        (
            StatusCode::BAD_REQUEST,
            Some("application/json"),
            json_error,
        ),
        (StatusCode::UNSUPPORTED_MEDIA_TYPE, None, parse_error),
        (StatusCode::FORBIDDEN, None, long.as_str()),
        (StatusCode::OK, None, "ok"),
    ];
    let mut seen = Vec::new();
    for (status, content_type, body) in cases {
        let (answered, reason) = refusal_reason(response(status, content_type, body)).await;
        let answered = answered.into_body().collect().await.unwrap().to_bytes();
        seen.push((reason, answered == body.as_bytes()));
    }

    assert_eq!(
        seen,
        [
            (Some("Bad Request: Session ID is required".to_owned()), true),
            (None, true),
            (Some("Unsupported Media Type".to_owned()), true),
            (Some("Forbidden".to_owned()), true),
            (None, true),
        ]
    );
}
