use pretty_assertions::assert_eq;
use rho_providers::model::{ContentBlock, Message, ToolCall};

use super::{SettledTurn, TurnEnd, TurnMark, TurnSave, UserRow};
use crate::session::{
    loaded_history::active_display_from_tree,
    snapshot_store::tests::{create_session, snapshot},
    tree::{DisplayMarks, SessionTree},
    Session,
};

// Covers: a load tells how each turn ended on the turn's last row, once: a
// turn that saved no row marks none, one that goes on from another within a
// prompt takes that one's end over, the result a load adds for a call left
// open is the turn's last row, and a branch tells only of its own
// turns, so a rewound or abandoned turn takes its end along.
// Owner: session persistence
#[test]
fn each_turn_of_a_branch_closes_on_its_last_row() {
    let (_root, _cwd, session) = create_session();
    let ended = |end, seconds: u64, continues| SettledTurn {
        end,
        took_ms: Some(seconds * 1000),
        continues,
        failure: (end == TurnEnd::Failed).then(|| rho_protocol::TurnError {
            kind: rho_protocol::TurnErrorKind::Provider,
            message: "provider down".into(),
        }),
    };
    let mut history = Vec::new();
    let mut revision = 0;
    let mut settle = |history: &mut Vec<Message>, rows: &[Message], settled: SettledTurn| {
        history.extend_from_slice(rows);
        revision += 1;
        session
            .save_turn(
                &snapshot(&session, revision, history.clone()),
                rows,
                DisplayMarks::default(),
                TurnMark::settling(TurnSave::Start, settled),
            )
            .unwrap();
        let tree = SessionTree::load(session.path()).unwrap();
        tree.active_leaf_id().unwrap().clone()
    };
    let ends = || {
        active_display_from_tree(&SessionTree::load(session.path()).unwrap())
            .unwrap()
            .into_iter()
            .map(|row| row.settled)
            .collect::<Vec<_>>()
    };
    let answered = ended(TurnEnd::Completed, 1, false);
    let first = settle(
        &mut history,
        &[Message::user_text("one"), Message::user_text("reply")],
        answered.clone(),
    );
    let before = history.clone();
    settle(&mut history, &[], ended(TurnEnd::Cancelled, 2, false));
    assert_eq!(
        ends(),
        vec![None, Some(answered.clone())],
        "a turn with no row"
    );

    settle(
        &mut history,
        &[Message::user_text("plan")],
        ended(TurnEnd::Completed, 3, false),
    );
    let whole = ended(TurnEnd::Failed, 4, true);
    settle(
        &mut history,
        &[Message::user_text("implement")],
        whole.clone(),
    );
    assert_eq!(
        ends(),
        vec![None, Some(answered.clone()), None, Some(whole)],
        "one prompt's two turns"
    );

    session.set_leaf(&first).unwrap();
    assert_eq!(ends(), vec![None, Some(answered.clone())], "rewound");
    history = before;
    let branch = ended(TurnEnd::Cancelled, 5, false);
    settle(
        &mut history,
        &[Message::user_text("another way")],
        branch.clone(),
    );
    assert_eq!(ends(), vec![None, Some(answered), Some(branch)], "branched");

    let open = Message::Assistant(
        vec![ContentBlock::ToolCall(ToolCall::new(
            "call".into(),
            "bash".into(),
            serde_json::json!({}),
        ))]
        .into(),
    );
    settle(&mut history, &[open], ended(TurnEnd::Failed, 6, false));
    assert_eq!(
        ends()[3..],
        [None, Some(ended(TurnEnd::Failed, 6, false))],
        "a call left open, closed by a row of the load's"
    );
}

/// Leaves the last save of `session` as an older rho writes it.
fn unmark_last_save(session: &Session) {
    let text = std::fs::read_to_string(session.path()).unwrap();
    let (rest, last) = text.trim_end().rsplit_once('\n').unwrap();
    let mut last: serde_json::Value = serde_json::from_str(last).unwrap();
    assert_eq!(
        last.as_object_mut().unwrap().remove("turn_save"),
        Some("step".into())
    );
    std::fs::write(session.path(), format!("{rest}\n{last}\n")).unwrap();
}

// Covers: a turn that saved rows but no end, as one the daemon died in,
// loads as stopped, on its own last row: not on a row added after it, nor
// on the turn before it, and also once a later turn followed, with a prompt
// or without, as one that delivers results. A turn the conversation moved
// back into was not cut off.
// Owner: session persistence
#[test]
fn a_turn_without_an_end_was_cut_off() {
    #[derive(Clone, Copy)]
    enum Save {
        Prompt,
        Delivery,
        Step,
        End(TurnEnd),
        /// The end of a turn that saved nothing before it, and no row.
        Whole(TurnEnd),
        /// The end of one an older rho ran.
        Unmarked(TurnEnd),
        Between,
    }
    use Save::{Between, Delivery, End, Prompt, Step, Unmarked, Whole};
    let stopped = || Some(SettledTurn::from(TurnEnd::Cancelled));
    let answered = || Some(SettledTurn::from(TurnEnd::Completed));
    let cases = [
        (
            "killed, then a shell command",
            vec![Prompt, Step, Between],
            vec![None, stopped(), None],
        ),
        (
            "killed, then prompted again",
            vec![Prompt, Prompt, End(TurnEnd::Completed)],
            vec![stopped(), None, answered()],
        ),
        (
            "killed in a turn that added no prompt",
            vec![Prompt, End(TurnEnd::Completed), Delivery, Step],
            vec![None, answered(), None, stopped()],
        ),
        (
            "killed, then results delivered",
            vec![Prompt, Step, Delivery, End(TurnEnd::Completed)],
            vec![None, stopped(), None, answered()],
        ),
        (
            "killed, then a delivery that failed at once",
            vec![Prompt, Step, Whole(TurnEnd::Failed)],
            vec![None, stopped()],
        ),
        (
            "killed, then prompted by an older rho",
            vec![Prompt, Step, Between, Unmarked(TurnEnd::Completed)],
            vec![None, stopped(), None, answered()],
        ),
        (
            "answered",
            vec![Prompt, Step, Step, End(TurnEnd::Completed)],
            vec![None, None, None, answered()],
        ),
        (
            "stopped, then a shell command",
            vec![Prompt, End(TurnEnd::Cancelled), Between],
            vec![None, stopped(), None],
        ),
    ];
    for (name, saves, expected) in cases {
        let (_root, _cwd, session) = create_session();
        let mut history = Vec::new();
        let mut nodes = Vec::new();
        for (revision, save) in (1..).zip(saves) {
            let row = match save {
                Whole(_) => Vec::new(),
                _ => vec![Message::user_text(format!("row {revision}"))],
            };
            history.extend_from_slice(&row);
            let snapshot = snapshot(&session, revision, history.clone());
            let marks = DisplayMarks::default();
            let settle = |save, end: TurnEnd| {
                session.save_turn(
                    &snapshot,
                    &row,
                    marks.clone(),
                    TurnMark::settling(save, end.into()),
                )
            };
            match save {
                Prompt => session
                    .save_snapshot_node(&snapshot, &row, marks.clone(), UserRow::Prompt)
                    .map(drop),
                Delivery => {
                    session.save_turn(&snapshot, &row, marks.clone(), TurnSave::Start.into())
                }
                Step => session.save_turn(&snapshot, &row, marks.clone(), TurnSave::Step.into()),
                End(end) => settle(TurnSave::Step, end),
                Whole(end) => settle(TurnSave::Start, end),
                Unmarked(end) => settle(TurnSave::Step, end).map(|()| unmark_last_save(&session)),
                Between => session.save_snapshot(&snapshot, &row),
            }
            .unwrap();
            let tree = SessionTree::load(session.path()).unwrap();
            nodes.push(tree.active_leaf_id().unwrap().clone());
        }
        let ends = || {
            active_display_from_tree(&SessionTree::load(session.path()).unwrap())
                .unwrap()
                .into_iter()
                .map(|row| row.settled)
                .collect::<Vec<_>>()
        };
        assert_eq!(ends(), expected, "{name}");
        if name == "answered" {
            session.set_leaf(&nodes[1]).unwrap();
            assert_eq!(ends(), vec![None, None], "moved back into the turn");
        }
    }
}
