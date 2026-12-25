use pretty_assertions::assert_eq;
use rho_protocol::TurnId;
use serde_json::json;

use super::*;
use crate::tui::{
    history_cache::{HistoryLineCache, HistoryLineSlice},
    tests::test_app,
    types::AssistantEntry,
    Entry, ReasoningEntry,
};

fn call(id: &str, text: Option<&str>, status: ToolStatus) -> ToolCallUpdate {
    ToolCallUpdate {
        id: ToolCallId::new(id),
        title: text.map(|_| TOOL_NAME.to_owned()),
        kind: None,
        status: Some(status),
        raw_input: text.map(|text| json!({ "text": text })),
        content: None,
        locations: None,
        display: None,
    }
}

fn wrote(message: &str, text: &str) -> SessionEvent {
    SessionEvent::AgentMessageChunk {
        message: MessageId::new(message),
        text: text.into(),
    }
}

fn past(end: PastEnd) -> SessionEvent {
    SessionEvent::PastTurnEnd {
        end,
        duration_ms: None,
        error: None,
    }
}

fn said(name: &str, text: &str, by: Speaker) -> Said {
    let (name, text) = (name.into(), text.into());
    Said { name, text, by }
}

fn message(text: &str, by: Speaker) -> DaemonView {
    DaemonView::Said(said("Pip", text, by))
}

// Covers: a message shown as sent that was refused, or not shown at all
// Owner: tui bot talk
#[test]
fn a_message_shows_once_it_is_sent() {
    let mut talk = BotTalk::with(SavedTalk::chat_with("Pip"));
    let mut calls = |id, text, status| talk.call(&call(id, text, status));

    assert_eq!(calls("1", Some("hi"), ToolStatus::Pending), Some(vec![]));
    let shown = Some(vec![message("hi", Speaker::Bot)]);
    assert_eq!(calls("1", None, ToolStatus::Completed), shown);
    assert_eq!(calls("2", Some("no"), ToolStatus::Pending), Some(vec![]));
    assert_eq!(calls("2", None, ToolStatus::Failed), None);
    assert_eq!(calls("3", None, ToolStatus::Completed), None);
}

// Covers: a turn that sent nothing and says nothing of it, or shows an earlier
// step's or turn's text; a sent answer, a command or a failed turn noted as silent; and
// a channel's text shown as if someone there had read it
// Owner: tui bot talk
#[test]
fn a_turn_that_sent_nothing_ends_with_what_the_model_wrote() {
    let command = SessionEvent::TurnEnded {
        turn: TurnId::new("t"),
        outcome: TurnOutcome::Answered {
            text: String::new(),
            stop: AnswerStop::Command,
        },
    };
    let mut talk = BotTalk::with(SavedTalk::chat_with("Pip"));
    for event in [wrote("a", "first"), wrote("b", "se"), wrote("b", "cond")] {
        assert_eq!(talk.unsent(&event), None);
    }
    assert_eq!(
        talk.unsent(&past(PastEnd::Answered)),
        Some(message("second", Speaker::Unsent))
    );
    assert_eq!(
        talk.unsent(&past(PastEnd::Answered)),
        Some(message("", Speaker::Unsent))
    );
    assert_eq!(talk.unsent(&past(PastEnd::Failed)), None);
    talk.unsent(&wrote("d", "cut of"));
    assert_eq!(
        talk.unsent(&past(PastEnd::TokenLimit)),
        Some(message("cut of", Speaker::Unsent))
    );
    assert_eq!(talk.unsent(&command), None);
    talk.call(&call("1", Some("hi"), ToolStatus::Completed));
    assert_eq!(talk.unsent(&past(PastEnd::Answered)), None);

    let whole = SessionEvent::TurnEnded {
        turn: TurnId::new("t"),
        outcome: TurnOutcome::Answered {
            text: "in one piece".into(),
            stop: AnswerStop::EndTurn,
        },
    };
    talk.unsent(&wrote("c", "before a tool"));
    let shown = Some(message("in one piece", Speaker::Unsent));
    assert_eq!(talk.unsent(&whole), shown);

    let mut talk = BotTalk::with(SavedTalk {
        place: BotPlace::Channel(1),
        ..SavedTalk::chat_with("Pip")
    });
    talk.unsent(&wrote("a", "for the owner"));
    assert_eq!(
        talk.unsent(&past(PastEnd::Answered)),
        Some(message("", Speaker::Unsent))
    );
}

// Covers: the bot's work shown among its messages, an error hidden with it,
// or work that the details don't bring back
// Owner: tui transcript
#[test]
fn only_the_details_show_the_work() {
    let mut app = test_app();
    app.show_bot_talk(Some(SavedTalk::chat_with("Pip")));
    let entries = [
        Entry::User("what's left?".into()),
        Entry::Reasoning(ReasoningEntry::new("hmm")),
        Entry::Assistant(AssistantEntry::new("The docs again")),
        Entry::Said(said("john", "in **bold**", Speaker::Other)),
        Entry::Said(said("Pip", "Only the **docs**.", Speaker::Bot)),
        Entry::Said(said("Pip", "The docs again", Speaker::Unsent)),
        Entry::Error("no network".into()),
    ];
    let lines = |app: &App| {
        let settings = app.info.runtime.history_render_settings(40, 0);
        let (mut cache, mut lines) = (HistoryLineCache::default(), Vec::new());
        let all = HistoryLineSlice {
            start: 0,
            count: 100,
        };
        cache.extend_visible_lines(&entries, settings, all, &mut lines, &|_, _| Vec::new());
        let text = |line: ratatui::text::Line<'_>| line.to_string().trim_end().to_owned();
        lines.into_iter().map(text).collect::<Vec<_>>()
    };

    let messages = lines(&app);
    assert_eq!(
        messages,
        [
            " what's left?",
            "",
            " john",
            "   in **bold**",
            "",
            " Pip",
            "   Only the docs.",
            "",
            " Pip",
            "   The docs again",
            "   not sent as a message",
            "",
            " error: no network",
            "",
        ]
    );
    assert!(app.toggle_bot_details());
    let details = lines(&app);
    let again = details
        .iter()
        .filter(|line| line.contains("The docs again"));
    assert_eq!(again.collect::<Vec<_>>(), [" The docs again"]);
    assert!(details.contains(&" hmm".to_owned()), "{details:?}");
    assert!(app.toggle_bot_details());
    assert_eq!(lines(&app), messages);
}
