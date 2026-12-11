use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{header, Method, Response, StatusCode};
use pretty_assertions::assert_eq;

use super::{refusal_reason, Admit, Asked, Body, Kind, Owner, Refusals, Windows, WINDOW};

fn kind(token: Option<&str>, status: StatusCode) -> Kind {
    Kind {
        token: token.map(|token| Owner(token.to_owned())),
        status,
        tokenless: None,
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

// Covers: through `observe`, mcp-remote's probe is not said; without a
// token, each reason has its own window, so one client's missing token
// cannot hide another's stale secret; a refusal is said with the request's
// session ID cut from its reason; its repeats are summed up as each window
// ends, once a window while they keep coming; and after a window with
// none, the next is said at once again.
// Owner: the refusal log's windows on a paused clock.
#[tokio::test(start_paused = true)]
async fn refusals_are_said_once_then_summed_up_each_window() {
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let heard = Arc::clone(&lines);
    let refusals = Refusals {
        dir: PathBuf::new(),
        windows: Arc::default(),
        say: Arc::new(move |line: &str| heard.lock().unwrap().push(line.to_owned())),
    };
    let session = "sid-0123456789abcdef";
    let refuse = |method: Method, probe: bool, status: StatusCode, text: String| {
        let refusals = &refusals;
        let asked = Asked {
            method,
            probe,
            secrets: vec![session.to_owned()],
        };
        async move {
            let refused = response(status, None, &text);
            refusals.observe(asked, None, refused).await;
        }
    };
    let no_session = || format!("Bad Request: Session {session} is required");
    let stuck = || {
        refuse(
            Method::POST,
            /*probe*/ false,
            StatusCode::BAD_REQUEST,
            no_session(),
        )
    };
    // Each sleep ends just past a window's end, after the timer has run.
    let past_the_window = WINDOW + Duration::from_millis(1);

    refuse(
        Method::GET,
        /*probe*/ true,
        StatusCode::BAD_REQUEST,
        no_session(),
    )
    .await;
    for text in ["missing bearer token", "invalid bearer token"] {
        refuse(
            Method::POST,
            /*probe*/ false,
            StatusCode::UNAUTHORIZED,
            text.to_owned(),
        )
        .await;
    }
    for _ in 0..3 {
        stuck().await;
    }
    tokio::time::sleep(past_the_window).await;
    stuck().await;
    tokio::time::sleep(WINDOW).await;
    tokio::time::sleep(WINDOW).await;
    stuck().await;

    let said = "rho mcp serve: refused POST /mcp: 400 Bad Request: Session <redacted> is required";
    let more = |count: &str| {
        format!(
            "rho mcp serve: refused {count} with 400 Bad Request: Session <redacted> is required in the last 60 s"
        )
    };
    assert_eq!(
        *lines.lock().unwrap(),
        [
            "rho mcp serve: refused POST /mcp: 401 missing bearer token".to_owned(),
            "rho mcp serve: refused POST /mcp: 401 invalid bearer token".to_owned(),
            said.to_owned(),
            more("2 more requests"),
            more("1 more request"),
            said.to_owned(),
        ]
    );
}
