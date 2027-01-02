use pretty_assertions::assert_eq;
use rho_protocol::{self as wire, EntryId, ErrorCode, HistoryEvent};

use super::fit_message;
use crate::app::daemon_host::sessions::feed::{
    replay::surfaces_tests::{self, feed_of, CREATE},
    tests::{asked, idle_feed, notice, saved, saved_ended, saved_messages, shown},
};
use rho_sdk::model::{self, AssistantMessage, Message, ToolCall, ToolResult};
use rho_sessions::app::session_events::{Boundary, SavedTranscript};
use rho_sessions::session::settled_turn::TurnEnd;

fn id(entry: &str) -> EntryId {
    EntryId::new(entry)
}

/// `event`, stamped with saved entry `after`, if any.
fn stamped(event: wire::SessionEvent, after: Option<&str>) -> HistoryEvent {
    let mut page = HistoryEvent::new(event);
    page.after_entry = after.map(id);
    page
}

/// A page as a client takes it: its events, each without when it was
/// saved, and the newest entry it left out.
fn page(response: wire::SessionHistoryResponse) -> (Vec<HistoryEvent>, Option<EntryId>) {
    let events = response
        .events
        .into_iter()
        .map(|mut event| {
            event.at = None;
            event
        })
        .collect();
    (events, response.earlier)
}

// Covers: a page holds the newest whole saved entries through `through`
// that fit, at least one, stamped as a reset stamps them, and names the
// newest it left out until it reaches the start; one entry the
// conversation no longer holds is `ConversationMoved`. A client paging
// back would otherwise miss or repeat rows, or page forever.
// Owner: daemon session feed history
#[test]
fn history_pages_back_through_the_saved_entries() {
    let feed = idle_feed();
    feed.end_turn(saved(&["one", "two"]));
    feed.end_turn(saved(&["three"]));
    feed.publish([notice("live")]);
    let (two, three) = {
        let state = feed.state();
        (
            state.transcript.bytes(1, 2, /*deferral*/ None),
            state.transcript.bytes(2, 3, /*deferral*/ None),
        )
    };
    for (name, through, max_bytes, expected) in [
        (
            "the newest entry alone",
            "three/0",
            three,
            (
                vec![stamped(shown("three"), Some("two/0"))],
                Some(id("two/0")),
            ),
        ),
        (
            "none fits: still one",
            "three/0",
            1,
            (
                vec![stamped(shown("three"), Some("two/0"))],
                Some(id("two/0")),
            ),
        ),
        (
            "two entries",
            "three/0",
            two + three,
            (
                vec![
                    stamped(shown("two"), Some("one/0")),
                    stamped(shown("three"), Some("two/0")),
                ],
                Some(id("one/0")),
            ),
        ),
        (
            "the start",
            "one/0",
            u64::MAX,
            (vec![stamped(shown("one"), None)], None),
        ),
        (
            "all",
            "three/0",
            u64::MAX,
            (
                vec![
                    stamped(shown("one"), None),
                    stamped(shown("two"), Some("one/0")),
                    stamped(shown("three"), Some("two/0")),
                ],
                None,
            ),
        ),
    ] {
        let response = feed
            .history(&asked(&id(through), max_bytes))
            .unwrap()
            .render();
        assert_eq!(page(response), expected, "{name}");
    }
    let Err(moved) = feed.history(&asked(&id("gone/0"), u64::MAX)) else {
        panic!("a page through an entry the conversation does not hold");
    };
    assert_eq!(moved.error_code(), Some(ErrorCode::ConversationMoved));
}

// Covers: the end of a turn is part of its last row's entry, so paging back
// an entry at a time shows each end once, where a reset shows it, also when
// the page boundary falls right after it.
// Owner: daemon session feed history
#[test]
fn paging_back_shows_each_turns_end_once() {
    let feed = idle_feed();
    feed.end_turn(saved_ended(&["one", "two"], TurnEnd::Cancelled));
    feed.end_turn(saved_ended(&["three"], TurnEnd::Failed));
    let mut through = Some(id("three/0"));
    let mut pages = Vec::new();
    while let Some(entry) = through {
        let (events, earlier) = page(feed.history(&asked(&entry, 1)).unwrap().render());
        pages.push(
            events
                .into_iter()
                .map(|event| event.event)
                .collect::<Vec<_>>(),
        );
        through = earlier;
    }
    let ended = |end| wire::SessionEvent::PastTurnEnd {
        end,
        duration_ms: None,
        error: None,
    };
    assert_eq!(
        pages,
        vec![
            vec![shown("three"), ended(wire::PastEnd::Failed)],
            vec![shown("two"), ended(wire::PastEnd::Stopped)],
            vec![shown("one")],
        ]
    );
}

// Covers: a page of messages has what was said and nothing of the work
// between, each under the entry a page of one byte then shows whole, a
// picture without its bytes, and a bot's post also when the page begins
// between its call and its result. A client would otherwise miss what was
// sent, or load every tool result and picture to find it.
// Owner: daemon session feed history
#[test]
fn a_page_of_messages_has_only_what_was_said() {
    let call = |id: &str, name: &str| {
        let arguments = serde_json::json!({"text": "posted", "command": "ls"});
        model::ContentBlock::ToolCall(ToolCall::new(id.into(), name.into(), arguments))
    };
    let result = |id: &str| Message::ToolResult(ToolResult::succeeded(id, "done").into());
    let picture = model::ContentBlock::Image(model::ImageContent {
        data: "YWJj".into(),
        mime_type: "image/png".into(),
    });
    let feed = idle_feed();
    feed.end_turn(saved_messages(&[
        Message::User(vec![model::ContentBlock::Text("look".into()), picture].into()),
        Message::assistant(AssistantMessage {
            reasoning_summary: Some("why".into()),
            ..AssistantMessage::from_content(vec![
                model::ContentBlock::Text("reply".into()),
                call("a", "bash"),
            ])
        }),
        result("a"),
        Message::Assistant(vec![call("b", "bash")].into()),
        result("b"),
        // The text after the call lets a page begin before its result.
        Message::Assistant(
            vec![
                call("c", "message_channel"),
                model::ContentBlock::Text("aside".into()),
            ]
            .into(),
        ),
        result("c"),
    ]));
    let read = |through: &str, max_bytes, only: Option<wire::HistoryFilter>| {
        let mut params = asked(&id(through), max_bytes);
        params.only = only;
        feed.history(&params).unwrap().render()
    };
    let said = |through: &str, max_bytes| {
        let page = read(through, max_bytes, Some(wire::HistoryFilter::Messages));
        let events: Vec<_> = page
            .events
            .into_iter()
            .map(|sent| {
                let what = match sent.event {
                    wire::SessionEvent::UserMessage { content, .. } => match content.as_slice() {
                        [wire::ContentBlock::Text { text }, wire::ContentBlock::DeferredImage { mime_type }] => {
                            format!("{text} {mime_type}")
                        }
                        other => panic!("{other:?}"),
                    },
                    wire::SessionEvent::AgentMessageChunk { text, .. } => text,
                    wire::SessionEvent::ToolCall(call) => {
                        call.raw_input.unwrap()["text"].as_str().unwrap().into()
                    }
                    other => panic!("{other:?}"),
                };
                (what, sent.entry.unwrap().to_string(), sent.after_entry)
            })
            .collect();
        (events, page.earlier)
    };
    let row = |what: &str, entry: &str| (what.to_owned(), entry.to_owned(), None);
    assert_eq!(
        said("row/6", u64::MAX),
        (
            vec![
                row("look image/png", "row/0"),
                // Its call waits for its result, so the two are one entry.
                row("reply", "row/2"),
                row("aside", "row/5"),
                row("posted", "row/6"),
            ],
            None
        ),
        "all"
    );
    assert_eq!(
        said("row/6", 1),
        (vec![row("posted", "row/6")], Some(id("row/5"))),
        "a post's result alone"
    );
    assert_eq!(
        said("row/4", 1),
        (Vec::new(), Some(id("row/2"))),
        "nothing said"
    );
    let whole = read("row/0", 1, /*only*/ None);
    assert!(
        matches!(
            &whole.events[0].event,
            wire::SessionEvent::UserMessage { content, .. }
                if matches!(&content[1], wire::ContentBlock::Image { data, .. } if data == "YWJj")
        ),
        "the picture's entry shows it whole: {whole:?}"
    );
}

// Covers: a page cuts its oldest entries until the rest fits one message,
// leaving out the newest entry at a cut where several meet, and an entry
// too large for a message alone comes as a notice after the entry before
// it. A page past the limit would close the client's connection.
// Owner: daemon session feed history
#[test]
fn a_page_fits_one_message() {
    let limit = super::PAGE_LIMIT;
    let no_surfaces = SavedTranscript::default().surfaces();
    let cut = |index, entry: &str| Boundary {
        index,
        entry: id(entry),
    };
    // Entries "a", "b" and "c" of one event each; "x", which has none,
    // meets "a" where "b" starts.
    let cuts = [cut(1, "a"), cut(1, "x"), cut(2, "b")];
    let page = |sizes: [usize; 3]| {
        ["a", "b", "c"]
            .into_iter()
            .zip(sizes)
            .map(|(text, bytes)| (stamped(notice(text), None), bytes))
            .collect()
    };
    for (name, sizes, expected) in [
        (
            "all fit",
            [1, 1, 1],
            (
                vec![notice("a"), notice("b"), notice("c")],
                Some(id("before")),
            ),
        ),
        (
            "the oldest cut",
            [limit, 1, 1],
            (vec![notice("b"), notice("c")], Some(id("x"))),
        ),
        ("two cut", [1, limit, 1], (vec![notice("c")], Some(id("b")))),
    ] {
        let response = fit_message(page(sizes), &cuts, Some(id("before")), &no_surfaces);
        let events = response
            .events
            .into_iter()
            .map(|event| event.event)
            .collect();
        assert_eq!((events, response.earlier), expected, "{name}");
    }

    let alone = fit_message(page([1, 1, limit]), &cuts, None, &no_surfaces);
    assert_eq!(
        (
            alone.events.len(),
            matches!(alone.events[0].event, wire::SessionEvent::Notice { .. }),
            alone.events[0].after_entry.clone(),
            alone.earlier,
        ),
        (1, true, Some(id("b")), Some(id("b"))),
        "an entry too large alone"
    );
}

// Covers: whole surfaces count toward the one message a page is, which
// would otherwise close the client's connection: the page gives up older
// entries for them, and its newest entry goes as saved when even that is
// not enough, so a client paging back always gets it.
// Owner: daemon session feed history
#[test]
fn whole_surfaces_keep_a_page_within_one_message() {
    let limit = super::PAGE_LIMIT;
    let feed = feed_of(&[("a", CREATE), ("a", "$/n = 2"), ("a", "$/n = 3")]);
    let surfaces = feed.state().transcript.surfaces();
    // The two updates: a call that opens and closes, twice, each event an
    // entry.
    let events: Vec<_> = feed
        .state()
        .transcript
        .events_from(2)
        .map(|event| event.event)
        .collect();
    let cuts = ["a", "b", "c"].map(id);
    let cuts: Vec<_> = (1..)
        .zip(cuts)
        .map(|(index, entry)| Boundary { index, entry })
        .collect();
    // Per event of the page sent, whether it carries its surface whole.
    for (name, sizes, expected) in [
        ("room for all", [1; 4], vec![true, true, false, false]),
        (
            "no room beside the oldest",
            [limit - 8, 1, 1, 1],
            vec![true, false, false],
        ),
        (
            "no room beside the newest",
            [1, 1, 1, limit - 1],
            vec![false],
        ),
    ] {
        let page = events
            .iter()
            .zip(sizes)
            .map(|(event, bytes)| (HistoryEvent::new(event.clone()), bytes))
            .collect();
        let response = fit_message(page, &cuts, Some(id("before")), &surfaces);
        let whole: Vec<_> = response
            .events
            .iter()
            .map(|sent| {
                let (_, _, messages) = surfaces_tests::shown(&sent.event).unwrap();
                messages[0].get("createSurface").is_some()
            })
            .collect();
        let left_out = events.len() - expected.len();
        let earlier = left_out.checked_sub(1).map(|cut| cuts[cut].entry.clone());
        assert_eq!(
            (whole, response.earlier),
            (expected, earlier.or(Some(id("before")))),
            "{name}"
        );
    }
}
