use pretty_assertions::assert_eq;

use super::*;

// Covers: a session another machine starts takes nothing of who started the
// daemon: not the trust in projects' code of their shell, nor the depth and
// limits of a session whose command it was.
// Owner: daemon_listen's default environment.
#[test]
fn other_machines_get_no_trust_and_no_session_of_the_daemons_starter() {
    let kept = ("PATH".to_owned(), "/bin".to_owned());
    let dropped = ProjectTrusts::variables().into_iter().chain([
        "RHO_SESSION_ID",
        "RHO_SESSION_DEPTH",
        "RHO_SESSION_SCOPE",
    ]);
    let process = dropped
        .map(|name| (name.to_owned(), "1".to_owned()))
        .chain([kept.clone()])
        .collect();

    let environment: Vec<_> = for_other_machines(process).into_iter().collect();

    assert_eq!(environment, [kept]);
}

// Covers: a host's event stream, which else lasts as long as the host, ends
// once its address was taken away, and so does a call still unanswered.
// Owner: daemon_listen's `until_cut`.
#[tokio::test]
async fn a_cut_ends_an_event_stream_and_an_unanswered_call() {
    let cut = CancellationToken::new();
    let endless = http_body_util::StreamBody::new(futures_util::stream::pending());
    let stream = until_cut(
        std::future::ready(Response::new(endless.boxed())),
        cut.clone(),
    )
    .await;
    let unanswered = until_cut(std::future::pending(), cut.clone());

    cut.cancel();

    let (stream, unanswered) = tokio::join!(stream.into_body().collect(), unanswered);
    assert!(stream.unwrap().to_bytes().is_empty());
    assert_eq!(unanswered.status(), StatusCode::SERVICE_UNAVAILABLE);
}
