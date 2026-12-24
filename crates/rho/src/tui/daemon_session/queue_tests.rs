use pretty_assertions::assert_eq;
use rho_protocol::{ClientError, RpcError};

use super::*;

// Covers: a prompt the daemon may have saved before it went away goes under a
// new key when sent again, so it runs twice; one the daemon refused, or
// another prompt, goes under the old key, so it never runs.
// Owner: sending a prompt again
#[test]
fn a_prompt_sent_again_keeps_its_key_while_the_daemon_may_have_it() {
    let refused = |code| ClientError::Rpc {
        method: "rho/session/prompt",
        error: RpcError::new(code, "refused"),
    };
    let content = |text: &str| vec![ContentBlock::Text { text: text.into() }];
    let mut session = DaemonSession::ended_for_tests(std::env::temp_dir());
    for (error, same_text, kept) in [
        (ClientError::Closed, true, true),
        (refused(ErrorCode::DaemonStopping), true, true),
        (refused(ErrorCode::SessionBusy), true, false),
        (ClientError::Closed, false, false),
    ] {
        let case = format!("{error}, same text: {same_text}");
        let (key, _) = session.prompt_key(&content("run it"));
        let error = DaemonFailure::from(error).into();
        session.note_unconfirmed(content("run it"), key.clone(), &error);

        let next = content(if same_text { "run it" } else { "another" });
        let (again, resent) = session.prompt_key(&next);
        assert_eq!((again == key, resent), (kept, kept), "{case}");
    }
}
