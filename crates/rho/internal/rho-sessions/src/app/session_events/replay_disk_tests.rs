use std::fs;

use super::{fixtures::call_block, SavedTranscript, SavedTurn};
use crate::{
    app::{
        session_events::{CallIds, LiveEvents, ReplayTools},
        session_runtime::NoTools,
    },
    session::{Session, TreeReader},
};
use rho_protocol::SessionEvent;
use rho_sdk::model::{AbortedAssistant, Message, ToolResult};

// Covers: a page beginning after an earlier call must keep the ids and joined
// results of a full attach. A replacement row must not appear under an old id,
// nor make the rest of the page disappear.
// Owner: saved transcript replay.
#[test]
fn each_cold_page_matches_the_attached_turn_and_survives_a_changed_record() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let session = Session::create_in_root(dir.path(), dir.path())?;
    for message in [
        Message::user_text("old prompt"),
        Message::Assistant(vec![call_block("a")].into()),
        Message::ToolResult(ToolResult::succeeded("a", "first").into()),
        Message::assistant_text("between calls"),
        Message::Assistant(vec![call_block("b")].into()),
        Message::ToolResult(ToolResult::succeeded("b", "second").into()),
        Message::assistant_text("latest reply"),
    ] {
        session.append_message(&message)?;
    }
    let tools = NoTools::new();
    let mut live = LiveEvents::new(dir.path(), tools.view(), /*configured_window*/ None);
    let reader = TreeReader::of(&session);
    let rows = reader.feed_rows(/*after*/ None)?;
    let mut attached = SavedTranscript::default();
    attached.push(SavedTurn::capture(
        &rows.rows,
        dir.path(),
        tools.view(),
        &mut CallIds::default(),
    ));
    let mut cold = SavedTranscript::default();
    cold.push(
        live.replay_saved(
            &rows,
            dir.path(),
            tools.view(),
            &ReplayTools::new(tools.view()),
        )
        .unwrap(),
    );
    let expected: Vec<_> = attached.events().map(|event| event.event).collect();
    for start in 0..expected.len() {
        let page: Vec<_> = cold.events_from(start).map(|event| event.event).collect();
        assert_eq!(page, expected[start..]);
    }
    // A slow client keeps its iterator while another request replaces the
    // file. Windows can refuse the rename if this reader still has it open.
    let mut paused = cold.events_from(0).map(|event| event.event);
    assert_eq!(paused.next().as_ref(), expected.first());
    assert!(session.replace_session_metadata(&[("setting", "updated")])?);
    assert_eq!(paused.collect::<Vec<_>>(), expected[1..]);
    assert_eq!(session.active_display_history()?, rows.rows);
    session.append_message(&Message::user_text("new turn"))?;
    let suffix = reader.feed_rows(live.replayed_through().as_ref())?;
    assert_eq!(suffix.rows.len(), 1);
    let bytes = fs::read_to_string(session.path())?;
    fs::write(
        session.path(),
        bytes.replacen(
            rows.rows[0].origin.as_ref().unwrap().node.as_str(),
            rows.rows[1].origin.as_ref().unwrap().node.as_str(),
            1,
        ),
    )?;
    let events: Vec<_> = cold.events_from(0).map(|event| event.event).collect();
    assert!(
        matches!(&events[0],SessionEvent::Notice{text} if text.contains("no longer available"))
    );
    assert_eq!(events[1..], expected[1..]);

    // A result that has changed its call id would open an extra orphan
    // call, shifting the captured ids for every later call.
    let old = serde_json::to_string(&rows.rows[2].message)?;
    let changed = Message::ToolResult(ToolResult::succeeded("z", "first").into());
    fs::write(
        session.path(),
        bytes.replace(&old, &serde_json::to_string(&changed)?),
    )?;
    let events: Vec<_> = cold.events_from(0).map(|event| event.event).collect();
    assert!(matches!(&events[1], SessionEvent::Notice { .. }));
    assert_eq!(events[2..], expected[2..]);
    Ok(())
}

// Covers: a saved call with no result closes after the whole branch, not
// before a later turn. Owner: saved transcript replay.
#[test]
fn unfinished_calls_close_after_the_last_group() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let session = Session::create_in_root(dir.path(), dir.path())?;
    session.append_message(&Message::AbortedAssistant(
        AbortedAssistant {
            content: vec![call_block("a")],
            ..Default::default()
        }
        .into(),
    ))?;
    session.append_message(&Message::assistant_text("later reply"))?;
    let mut first = TreeReader::of(&session).feed_rows(/*after*/ None)?;
    let tools = NoTools::new();
    let mut full = SavedTranscript::default();
    full.push(SavedTurn::capture(
        &first.rows,
        dir.path(),
        tools.view(),
        &mut CallIds::default(),
    ));
    let mut last = crate::session::tree::DisplayRows::default();
    last.rows = first.rows.split_off(1);
    last.final_group = true;
    first.final_group = false;
    let mut live = LiveEvents::new(dir.path(), tools.view(), /*configured_window*/ None);
    let mut split = SavedTranscript::default();
    for group in [first, last] {
        split.push(
            live.replay_saved(
                &group,
                dir.path(),
                tools.view(),
                &ReplayTools::new(tools.view()),
            )
            .unwrap(),
        );
    }
    let expected: Vec<_> = full.events().map(|event| event.event).collect();
    assert!(
        matches!(expected.last(), Some(SessionEvent::ToolCall(update)) if update.status==Some(rho_protocol::ToolStatus::Failed))
    );
    for start in 0..expected.len() {
        let page: Vec<_> = split.events_from(start).map(|event| event.event).collect();
        assert_eq!(page, expected[start..]);
    }
    Ok(())
}
