use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{CompactionTrigger, ErrorCode, SessionTreeParams, TreeRowContent};
use rho_sdk::provider::{ModelProvider, ScriptedProvider, ScriptedTurn};
use tempfile::TempDir;

use super::switch_to;
use crate::app::daemon_host::{
    sessions::{
        handoff_test_support::{
            answer, answered_session, compactions, failed, history, model, native_answer, run_on,
            running_model, sessions_in, Seen, SUMMARY,
        },
        LoadedSession,
    },
    wire::session_to_wire,
};

/// Switches `session` to `provider`'s model as a person's change does;
/// the change's answer, as its error code.
async fn switch(session: &LoadedSession, provider: ScriptedProvider) -> Result<(), i64> {
    let mut runtime = session.engine.lock().await;
    let runtime = runtime.as_mut().unwrap().as_rho_mut().unwrap();
    let config = session.config();
    let provider: Arc<dyn ModelProvider> = Arc::new(provider);
    let switch = runtime.switch_to_provider_for_tests(provider, &config);
    switch_to(session, runtime, switch, /*setup*/ false, &config)
        .await
        .map(|_| ())
        .map_err(|error| error.code)
}

// Covers: a person's switch to another model of a conversation under way
// hands it off: clients see the compaction start as a handoff with its
// `handoff` event under the same id, then its end; a completed one sends
// the `handoff` again with its summary before it ends, switches the model,
// keeps only portable history, replays as the handoff with its summary then
// its completion, and lists as a handoff tree row with that summary. One whose every summary
// writer fails answers `HandoffFailed` and leaves the session on its model
// with its history and tree as they were; its events stay live only.
// Owner: daemon model switch handoff.
#[tokio::test]
async fn a_model_switch_hands_off_and_a_failed_one_keeps_the_model() {
    struct Case {
        name: &'static str,
        /// What the outgoing model answers the summary request with.
        outgoing: ScriptedTurn,
        /// What the incoming model answers, should it be asked.
        incoming: Vec<ScriptedTurn>,
        answer: Result<(), i64>,
        live: Vec<Seen>,
        model: &'static str,
        kinds: Vec<&'static str>,
        replayed: Vec<Seen>,
        /// The summary each handoff row of the tree carries.
        tree: Vec<Option<String>>,
    }
    let handoff = |summary: Option<&str>| Seen::Handoff {
        from: "outgoing".into(),
        to: "incoming".into(),
        summary: summary.map(str::to_owned),
    };
    let cases = [
        Case {
            name: "the outgoing model writes the summary",
            outgoing: answer(SUMMARY),
            incoming: vec![],
            answer: Ok(()),
            live: vec![
                Seen::Started(Some(CompactionTrigger::Handoff)),
                handoff(None),
                handoff(Some(SUMMARY)),
                Seen::Completed,
            ],
            model: "incoming",
            // The switch notice comes after the summary.
            kinds: vec!["user", "summary", "user"],
            replayed: vec![handoff(Some(SUMMARY)), Seen::Completed],
            tree: vec![Some(SUMMARY.to_owned())],
        },
        Case {
            name: "every summary writer fails",
            outgoing: failed(),
            incoming: vec![failed()],
            answer: Err(ErrorCode::HandoffFailed.code()),
            live: vec![
                Seen::Started(Some(CompactionTrigger::Handoff)),
                handoff(None),
                Seen::Failed,
            ],
            model: "outgoing",
            kinds: vec!["user", "assistant"],
            // Live only, so a reset replays them until a turn saves.
            replayed: vec![
                Seen::Started(Some(CompactionTrigger::Handoff)),
                handoff(None),
                Seen::Failed,
            ],
            tree: vec![],
        },
    ];

    for case in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = sessions_in(&home);
        let outgoing = ScriptedProvider::new(
            model("outgoing"),
            [answer("done the first part"), case.outgoing],
        );
        let session = answered_session(&sessions, &root, outgoing).await;

        let answered = switch(
            &session,
            ScriptedProvider::new(model("incoming"), case.incoming),
        )
        .await;

        let (live, live_one) = compactions(session.feed.buffered_for_tests());
        let (replayed, replayed_one) = compactions(session.feed.reset_replay_for_tests());
        let (kinds, summary) = history(&session);
        let tree = sessions
            .tree(SessionTreeParams::new(session_to_wire(session.id.clone())))
            .await
            .unwrap();
        let tree: Vec<Option<String>> = tree
            .rows
            .into_iter()
            .filter_map(|row| match row.content {
                TreeRowContent::Compaction { handoff, .. } => Some(handoff?.summary),
                _ => None,
            })
            .collect();
        assert_eq!(
            (answered, live, live_one, running_model(&session), kinds),
            (
                case.answer,
                case.live,
                true,
                case.model.to_owned(),
                case.kinds
            ),
            "{}",
            case.name
        );
        assert_eq!(
            (replayed, replayed_one, summary, tree),
            (
                case.replayed,
                true,
                case.tree.first().cloned().flatten(),
                case.tree
            ),
            "{}",
            case.name
        );
    }
}

// Covers: only a change of model with a reply to hand off writes a summary:
// a switch that keeps the model id keeps the history, and a second switch
// before any reply (A→B→C, as queued changes apply) writes no second one.
// Owner: daemon model switch handoff.
#[tokio::test]
async fn only_a_new_model_with_a_reply_to_hand_off_writes_a_summary() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = sessions_in(&home);
    let outgoing = ScriptedProvider::new(model("outgoing"), [answer("done the first part")]);
    let session = answered_session(&sessions, &root, outgoing).await;
    let started = |session: &LoadedSession| {
        compactions(session.feed.buffered_for_tests())
            .0
            .into_iter()
            .filter(|seen| matches!(seen, Seen::Started(_)))
            .count()
    };

    let mut steps = Vec::new();
    // The same model on a new provider, which then writes the summary.
    let switches = [
        ("outgoing", vec![answer("summary text")]),
        ("second", vec![]),
        ("third", vec![]),
    ];
    for (to, turns) in switches {
        let answered = switch(&session, ScriptedProvider::new(model(to), turns)).await;
        steps.push((answered, running_model(&session), started(&session)));
    }

    assert_eq!(
        steps,
        [
            (Ok(()), "outgoing".to_owned(), 0),
            (Ok(()), "second".to_owned(), 1),
            (Ok(()), "third".to_owned(), 1),
        ]
    );
}

// Covers: on history the session's model cannot read, as after a reopen on
// another model, a switch back to the model that wrote it keeps the history,
// since that model reads all of it, and a switch to a third model hands off
// from the writer, not from the model the session never ran a turn on.
// Owner: daemon model switch handoff.
#[tokio::test]
async fn a_switch_from_history_another_model_wrote_hands_off_from_the_writer() {
    struct Case {
        name: &'static str,
        to: &'static str,
        turns: Vec<ScriptedTurn>,
        live: Vec<Seen>,
        kinds: Vec<&'static str>,
    }
    let cases = [
        Case {
            name: "back to the writer",
            to: "writer",
            turns: vec![],
            live: vec![],
            // The notices of both switches.
            kinds: vec!["user", "assistant", "user", "user"],
        },
        Case {
            name: "on to a third model",
            to: "third",
            turns: vec![answer(SUMMARY)],
            live: vec![
                Seen::Started(Some(CompactionTrigger::Handoff)),
                Seen::Handoff {
                    from: "writer".into(),
                    to: "third".into(),
                    summary: None,
                },
                Seen::Handoff {
                    from: "writer".into(),
                    to: "third".into(),
                    summary: Some(SUMMARY.into()),
                },
                Seen::Completed,
            ],
            // The reopen's notice, which no reply followed, then the
            // switch's.
            kinds: vec!["user", "summary", "user", "user"],
        },
    ];

    for case in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = sessions_in(&home);
        let writer = ScriptedProvider::new(model("writer"), [native_answer("done the first part")]);
        let session = answered_session(&sessions, &root, writer).await;
        run_on(&session, ScriptedProvider::new(model("reopened"), [])).await;

        let answered = switch(&session, ScriptedProvider::new(model(case.to), case.turns)).await;

        let (live, one) = compactions(session.feed.buffered_for_tests());
        let (kinds, _) = history(&session);
        assert_eq!(
            (answered, live, one, kinds, running_model(&session)),
            (Ok(()), case.live, true, case.kinds, case.to.to_owned()),
            "{}",
            case.name
        );
    }
}

// Covers: a handoff whose summary could not be saved answers `HandoffFailed`,
// and a switch to another model sent again is refused before anything shows,
// on the model it was on, rather than saving the summarized history as no
// handoff: there is no reply left to hand off, so it would switch silently.
// Owner: daemon model switch handoff.
#[cfg(unix)]
#[tokio::test]
async fn a_switch_after_an_unsaved_handoff_is_refused() {
    use std::os::unix::fs::PermissionsExt;

    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = sessions_in(&home);
    let outgoing = ScriptedProvider::new(
        model("outgoing"),
        [answer("done the first part"), answer(SUMMARY)],
    );
    let session = answered_session(&sessions, &root, outgoing).await;
    let path = {
        let runtime = session.engine.try_lock().unwrap();
        runtime
            .as_ref()
            .unwrap()
            .as_rho()
            .unwrap()
            .saved_path_for_tests()
    };
    let writable = |mode| {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    writable(0o444);
    // Root or CAP_DAC_OVERRIDE can still write a read-only file.
    if std::fs::OpenOptions::new().append(true).open(&path).is_ok() {
        writable(0o644);
        return;
    }

    let first = switch(&session, ScriptedProvider::new(model("incoming"), [])).await;
    let shown = compactions(session.feed.buffered_for_tests()).0.len();
    let again = switch(&session, ScriptedProvider::new(model("third"), [])).await;
    let shown_again = compactions(session.feed.buffered_for_tests()).0.len();
    writable(0o644);

    let refused = Err(ErrorCode::HandoffFailed.code());
    assert_eq!(
        (first, again, shown_again - shown, running_model(&session)),
        (refused, refused, 0, "outgoing".to_owned())
    );
}
