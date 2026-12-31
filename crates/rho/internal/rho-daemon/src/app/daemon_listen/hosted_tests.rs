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
