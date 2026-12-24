use pretty_assertions::assert_eq;
use rho_protocol::{CompactionTrigger, SessionEvent as WireEvent, TurnOutcome};
use rho_sdk::provider::{ScriptedProvider, ScriptedTurn};
use tempfile::TempDir;

use super::super::handoff_test_support::{
    answer, answered_session, compactions, failed, history, model, native_answer, prompt, run_on,
    running_model, sessions_in, Seen, SUMMARY,
};

/// How a turn ended, as clients hear it.
#[derive(Debug, PartialEq)]
enum Ended {
    Answered(String),
    Failed,
}

/// How the latest of `events`' turns ended.
fn last_turn(events: &[WireEvent]) -> Option<Ended> {
    events.iter().rev().find_map(|event| match event {
        WireEvent::TurnEnded { outcome, .. } => Some(match outcome {
            TurnOutcome::Answered { text, .. } => Ended::Answered(text.clone()),
            TurnOutcome::Failed { .. } => Ended::Failed,
            other => panic!("unexpected turn outcome {other:?}"),
        }),
        _ => None,
    })
}

// Covers: a turn about to start on history its model may not be sent, as
// after a reopen on another model, hands the conversation off first, from
// the model that wrote it to the session's, within the turn: clients see
// the handoff, then the turn answers on the summary. With the writer out of
// reach and no compaction model, the session's model writes the summary. A
// handoff that fails fails the turn without sending its prompt, and leaves
// the history as it was; history the session's model wrote needs none.
// Owner: daemon turn-start handoff.
#[tokio::test]
async fn a_turn_on_history_its_model_cannot_read_hands_off_first() {
    struct Case {
        name: &'static str,
        /// The model the session moves to before the next prompt, with
        /// what it answers; `None` keeps the writer.
        incoming: Option<Vec<ScriptedTurn>>,
        /// What the writer answers after its first reply.
        writer: Vec<ScriptedTurn>,
        live: Vec<Seen>,
        kinds: Vec<&'static str>,
        ended: Ended,
        model: &'static str,
    }
    let handoff = |summary: Option<&str>| Seen::Handoff {
        from: "writer".into(),
        to: "incoming".into(),
        summary: summary.map(str::to_owned),
    };
    let cases = [
        Case {
            name: "the session's model wrote the history",
            incoming: None,
            writer: vec![answer("carried on")],
            live: vec![],
            kinds: vec!["user", "assistant", "user", "assistant"],
            ended: Ended::Answered("carried on".into()),
            model: "writer",
        },
        Case {
            name: "another model wrote it",
            incoming: Some(vec![answer(SUMMARY), answer("carried on")]),
            writer: vec![],
            live: vec![
                Seen::Started(Some(CompactionTrigger::Handoff)),
                handoff(None),
                handoff(Some(SUMMARY)),
                Seen::Completed,
            ],
            // The switch notice, which no reply followed, is kept.
            kinds: vec!["user", "summary", "user", "user", "assistant"],
            ended: Ended::Answered("carried on".into()),
            model: "incoming",
        },
        Case {
            name: "every summary writer fails",
            incoming: Some(vec![failed()]),
            writer: vec![],
            live: vec![
                Seen::Started(Some(CompactionTrigger::Handoff)),
                handoff(None),
                Seen::Failed,
            ],
            // The switch notice; the prompt is not sent.
            kinds: vec!["user", "assistant", "user"],
            ended: Ended::Failed,
            model: "incoming",
        },
    ];

    for case in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = sessions_in(&home);
        let mut writer = vec![native_answer("done the first part")];
        writer.extend(case.writer);
        let writer = ScriptedProvider::new(model("writer"), writer);
        let session = answered_session(&sessions, &root, writer).await;
        if let Some(turns) = case.incoming {
            run_on(&session, ScriptedProvider::new(model("incoming"), turns)).await;
        }

        // The prompt is answered once the turn is under way, its handoff
        // included, so a handoff that fails ends the turn, not the prompt.
        let ended_early = prompt(&sessions, &session, "go on").await;

        let events = session.feed.buffered_for_tests();
        let ended = last_turn(&events);
        let (live, one) = compactions(events);
        let (kinds, _) = history(&session);
        assert_eq!(
            (
                live,
                one,
                kinds,
                ended_early,
                ended,
                running_model(&session)
            ),
            (
                case.live,
                true,
                case.kinds,
                None,
                Some(case.ended),
                case.model.to_owned()
            ),
            "{}",
            case.name
        );
    }
}

// Covers: `/handoff` starts the session over on its own model, as clients
// see it (`from` and `to` both the session's model) even when another model
// wrote history the session's model cannot read; it answers with what it
// did, keeps no reply verbatim, and is refused before it begins when
// nothing follows the last handoff.
// Owner: daemon `/handoff` command.
#[tokio::test]
async fn handoff_command_starts_over_on_the_sessions_model() {
    struct Case {
        name: &'static str,
        /// The model the session moves to before `/handoff`, with what it
        /// answers; `None` keeps the writer, which then writes the summary.
        incoming: Option<Vec<ScriptedTurn>>,
        model: &'static str,
        kinds: Vec<&'static str>,
    }
    let cases = [
        Case {
            name: "on history its model wrote",
            incoming: None,
            model: "writer",
            kinds: vec!["user", "summary"],
        },
        Case {
            name: "on history another model wrote",
            incoming: Some(vec![answer(SUMMARY)]),
            model: "incoming",
            // The switch notice, which no reply followed, is kept.
            kinds: vec!["user", "summary", "user"],
        },
    ];
    for case in cases {
        let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
        let sessions = sessions_in(&home);
        let writer = ScriptedProvider::new(
            model("writer"),
            vec![native_answer("done the first part"), answer(SUMMARY)],
        );
        let session = answered_session(&sessions, &root, writer).await;
        if let Some(turns) = case.incoming {
            run_on(&session, ScriptedProvider::new(model("incoming"), turns)).await;
        }

        let ended_early = prompt(&sessions, &session, "/handoff keep the plan").await;
        let events = session.feed.buffered_for_tests();
        let answered = matches!(last_turn(&events), Some(Ended::Answered(_)));
        let (live, one) = compactions(events);
        let (kinds, summary) = history(&session);
        // Nothing follows the handoff yet.
        let again = prompt(&sessions, &session, "/handoff").await;

        let side = || case.model.to_owned();
        assert_eq!(
            (
                ended_early,
                answered,
                live,
                one,
                kinds,
                summary.as_deref(),
                matches!(again, Some(TurnOutcome::Failed { .. })),
            ),
            (
                None,
                true,
                vec![
                    Seen::Started(Some(CompactionTrigger::Handoff)),
                    Seen::Handoff {
                        from: side(),
                        to: side(),
                        summary: None
                    },
                    Seen::Handoff {
                        from: side(),
                        to: side(),
                        summary: Some(SUMMARY.into())
                    },
                    Seen::Completed,
                ],
                true,
                case.kinds,
                Some(SUMMARY),
                true,
            ),
            "{}",
            case.name
        );
    }
}
