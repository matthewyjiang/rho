use pretty_assertions::assert_eq;
use rho_protocol::{display::Presentation, TurnId};
use serde_json::json;

use super::*;
use crate::tui::{
    history_cache::{HistoryLineCache, HistoryLineSlice},
    tests::test_app,
    types::{AssistantEntry, ToolEntry},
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

fn prompt() -> SessionEvent {
    SessionEvent::UserMessage {
        message: MessageId::new("p"),
        content: Vec::new(),
        steer: None,
    }
}

/// What `event` says of a turn the person wrote in.
fn unsent(talk: &mut BotTalk, event: &SessionEvent) -> Option<DaemonView> {
    talk.heard(&prompt(), /*origin*/ None, /*about*/ None);
    talk.unsent(event)
}

// Covers: a message shown as sent that was refused, or not shown at all
// Owner: tui bot talk
#[test]
fn a_message_shows_once_it_is_sent() {
    let mut talk = BotTalk::with(crate::tui::bot_talk::chat_with("Pip"));
    let mut calls = |id, text, status| talk.call(&call(id, text, status));

    assert_eq!(calls("1", Some("hi"), ToolStatus::Pending), Some(vec![]));
    let shown = Some(vec![message("hi", Speaker::Bot)]);
    assert_eq!(calls("1", None, ToolStatus::Completed), shown);
    assert_eq!(calls("2", Some("no"), ToolStatus::Pending), Some(vec![]));
    assert_eq!(calls("2", None, ToolStatus::Failed), None);
    assert_eq!(calls("3", None, ToolStatus::Completed), None);

    let mut replay = talk.again();
    let mut opened = call("4", Some("done"), ToolStatus::Pending);
    opened.raw_input = Some(json!({"destination":"100", "text":"done"}));
    let mut completed = call("4", None, ToolStatus::Completed);
    let link = "https://discord.com/channels/50/100/1";
    completed.content = Some(vec![ToolContent::Text { text: link.into() }]);
    assert_eq!(replay.call(&opened), Some(vec![]));
    assert_eq!(
        replay.call(&completed),
        Some(vec![message(
            &format!("Posted to Discord: {link}\ndone"),
            Speaker::Bot
        )])
    );
}

// Covers: a turn that sent nothing and says nothing of it, or shows an earlier
// step's or turn's text; a sent answer, a reaction, a surface, a command or a
// failed turn noted as silent; a post in a channel taken for an answer; and a
// channel's text shown as if someone there had read it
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
    let mut talk = BotTalk::with(crate::tui::bot_talk::chat_with("Pip"));
    for event in [wrote("a", "first"), wrote("b", "se"), wrote("b", "cond")] {
        assert_eq!(unsent(&mut talk, &event), None);
    }
    assert_eq!(
        unsent(&mut talk, &past(PastEnd::Answered)),
        Some(message("second", Speaker::Unsent))
    );
    assert_eq!(
        unsent(&mut talk, &past(PastEnd::Answered)),
        Some(message("", Speaker::Unsent))
    );
    assert_eq!(unsent(&mut talk, &past(PastEnd::Failed)), None);
    unsent(&mut talk, &wrote("d", "cut of"));
    assert_eq!(
        unsent(&mut talk, &past(PastEnd::TokenLimit)),
        Some(message("cut of", Speaker::Unsent))
    );
    assert_eq!(unsent(&mut talk, &command), None);
    talk.call(&call("1", Some("hi"), ToolStatus::Completed));
    assert_eq!(unsent(&mut talk, &past(PastEnd::Answered)), None);
    let react = ToolCallUpdate {
        title: Some(REACT.to_owned()),
        raw_input: Some(json!({ "emoji": "👍" })),
        ..call("2", None, ToolStatus::Completed)
    };
    let shown = Some(vec![message("👍", Speaker::Reaction)]);
    assert_eq!(talk.call(&react), shown);
    assert_eq!(unsent(&mut talk, &past(PastEnd::Answered)), None);
    for (text, ends) in [
        ("It's out.", Some(message("It's out.", Speaker::Unsent))),
        ("", None),
    ] {
        let mut post = call("4", Some("hi"), ToolStatus::Completed);
        post.raw_input = Some(json!({ "destination": "100", "text": "hi" }));
        talk.call(&post);
        unsent(&mut talk, &wrote("e", text));
        assert_eq!(unsent(&mut talk, &past(PastEnd::Answered)), ends, "{text}");
    }
    let silent = Some(message("", Speaker::Unsent));
    for (does, ends) in [("createSurface", None), ("deleteSurface", silent)] {
        let card = ToolCallUpdate {
            content: Some(vec![ToolContent::Surface {
                surface: "plan".into(),
                messages: vec![json!({ does: { "surfaceId": "plan" } })],
            }]),
            ..call("3", None, ToolStatus::Completed)
        };
        assert_eq!(talk.call(&card), None);
        assert_eq!(unsent(&mut talk, &past(PastEnd::Answered)), ends, "{does}");
    }

    let whole = SessionEvent::TurnEnded {
        turn: TurnId::new("t"),
        outcome: TurnOutcome::Answered {
            text: "in one piece".into(),
            stop: AnswerStop::EndTurn,
        },
    };
    unsent(&mut talk, &wrote("c", "before a tool"));
    let shown = Some(message("in one piece", Speaker::Unsent));
    assert_eq!(unsent(&mut talk, &whole), shown);

    // In a channel, whoever began the turn.
    let mut talk = BotTalk::with(SavedTalk {
        channel: Some("agents".into()),
        ..crate::tui::bot_talk::chat_with("Pip")
    });
    talk.unsent(&wrote("a", "for the owner"));
    assert_eq!(
        talk.unsent(&past(PastEnd::Answered)),
        Some(message("", Speaker::Unsent))
    );
}

// Covers: the bot's notes to itself, in a turn that another session, Rho or
// news of its work began, shown to the person as unsent messages; or its
// answer to them lost since something else began the turn, or they acted on a
// surface; or its note that nothing is needed, once it was reminded
// Owner: tui bot talk
#[test]
fn only_a_turn_the_person_had_a_part_in_says_that_it_sent_nothing() {
    let session = MessageOrigin::session(SessionId::new("s"), /*title*/ None);
    let restart = MessageOrigin::rho(rho_protocol::RhoNotice::Restart);
    let card = || SessionEvent::Card {
        title: "Ready?".into(),
        markdown: String::new(),
        plain: String::new(),
        tone: rho_protocol::CardTone::Neutral,
        display: None,
    };
    let process = NotificationSubject::Process { id: "p1".into() };
    let news = (card(), None, Some(process));
    let answer = (card(), None, Some(NotificationSubject::Answer));
    let reminder = (card(), None, Some(NotificationSubject::Reminder));
    let from_session = (prompt(), Some(session), None);
    let from_person = (prompt(), None, None);
    let mut talk = BotTalk::with(crate::tui::bot_talk::chat_with("Pip"));
    for (heard, joined) in [
        (vec![news.clone()], false),
        (vec![from_person.clone()], true),
        (vec![from_person.clone(), reminder.clone()], false),
        (vec![from_person.clone(), reminder, from_person], true),
        // The turn before was theirs, this one isn't.
        (vec![from_session.clone()], false),
        (vec![(prompt(), Some(restart), None)], false),
        (vec![from_session, (prompt(), None, None)], true),
        (vec![news, answer], true),
    ] {
        for (event, origin, about) in &heard {
            talk.heard(event, origin.as_ref(), about.as_ref());
        }
        talk.unsent(&wrote("a", "Nothing new."));
        let shown = joined.then(|| message("Nothing new.", Speaker::Unsent));
        assert_eq!(talk.unsent(&past(PastEnd::Answered)), shown, "{heard:?}");
    }
}

// Covers: a reaction under the bot's own message, what the person wrote to it
// since, or an older @
// Owner: tui bot talk
#[test]
fn a_reaction_stands_under_the_message_that_asked() {
    let row = |name, text, by| Entry::Said(said(name, text, by));
    let mut rows = vec![
        row("john", "@Pip is it done?", Speaker::Other),
        row("Pip", "Yes.", Speaker::Bot),
        row("john", "@Pip thanks", Speaker::Other),
        row("Pip", "You're welcome.", Speaker::Bot),
        Entry::User("and the docs?".into()),
    ];
    let mut app = test_app();
    app.history.set_entries(rows.clone());

    app.insert_reaction(said("Pip", "👍", Speaker::Reaction));

    rows.insert(3, row("Pip", "👍", Speaker::Reaction));
    let shown = |rows: &[Entry]| {
        rows.iter()
            .map(|row| format!("{row:?}"))
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(app.history.entries()), shown(&rows));
}

// Covers: the bot's work shown among its messages, an error hidden with it,
// or work that the details don't bring back
// Owner: tui transcript
#[test]
fn only_the_details_show_the_work() {
    let mut app = test_app();
    app.show_bot_talk(Some(crate::tui::bot_talk::chat_with("Pip")));
    let entries = [
        Entry::User("what's left?".into()),
        Entry::Reasoning(ReasoningEntry::new("hmm")),
        Entry::Assistant(AssistantEntry::new("The docs again")),
        Entry::Said(said("john", "in **bold**", Speaker::Other)),
        Entry::Said(said("Pip", "👍", Speaker::Reaction)),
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
            "   👍 Pip",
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

// Covers: how an approval ended hidden with the bot's work, or news for the
// model shown among the messages
// Owner: tui transcript
#[test]
fn a_card_for_the_person_stays_among_the_messages() {
    let ended = NotificationSubject::BotApproval {
        session: None,
        machine: None,
    };
    let trigger = NotificationSubject::Trigger { name: "ci".into() };
    for (about, stays) in [(Some(ended), true), (Some(trigger), false), (None, false)] {
        let mut card = told(
            "john asked for work in ~/shop: approved".into(),
            String::new(),
        );
        card.visibility = NotificationVisibility::Conversation;
        let mut views = [DaemonView::Card(Box::new(card))];
        count_as_work(&mut views, about.as_ref());
        let [DaemonView::Card(card)] = views else {
            unreachable!("it stays a card");
        };
        let card = Presentation::Notification(card);
        let entry = ToolEntry::new(card, /*expanded*/ false, None, None);
        assert_eq!(entry.is_said(), stays, "{about:?}");
    }
}
