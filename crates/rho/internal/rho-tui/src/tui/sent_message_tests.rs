use pretty_assertions::assert_eq;
use rho_protocol::{BotAsker, BotChannelName, DiscordMessage, MessageOrigin, RhoNotice, SessionId};

use super::{user_view, DaemonView};
use rho_sessions::app::RESUME_NOTICE;

/// What a view shows: the person's row, a notice, or a card's title, the
/// subtitle it shows expanded, and its whole text.
#[derive(Debug, PartialEq)]
enum Shown {
    User(String),
    Notice(String),
    Card {
        title: String,
        subtitle: Option<String>,
        body: String,
    },
}

fn shown(view: DaemonView) -> Shown {
    match view {
        DaemonView::User(text) => Shown::User(text),
        DaemonView::Notice(text) => Shown::Notice(text),
        DaemonView::LineCard(card) => Shown::Card {
            title: card.title,
            subtitle: card.subtitle,
            body: card.body,
        },
        other => panic!("not a user message's view: {other:?}"),
    }
}

// Covers: a user message shows as the person's row without an origin; as
// the restart notice for rho's restart turn; otherwise as a card titled by
// its sender and first line, as plain text: a session by its title's first line, or its
// short id without one, rho by name, and an unknown kind by no one, so it
// never passes for the person's; one from Discord as people see it there.
// Owner: TUI transcript view of message origins (`sent_message.rs`).
#[test]
fn user_messages_show_who_wrote_them() {
    let id = "1f64ce0c-0b3a-4f0e-9c1e-2d7f5a6b8c90";
    let session = |title: Option<&str>| {
        Some(MessageOrigin::session(
            SessionId::new(id),
            title.map(str::to_owned),
        ))
    };
    let text = "\n**PR 1** is ready for review: #2339\nCI is green.";
    let card = |title: &str, subtitle: Option<String>| Shown::Card {
        title: title.to_owned(),
        subtitle,
        body: text.to_owned(),
    };
    let from = format!("from session {id}");
    let cases = [
        (None, Shown::User(text.to_owned())),
        (
            Some(MessageOrigin::rho(RhoNotice::Restart)),
            Shown::Notice(RESUME_NOTICE.to_owned()),
        ),
        (
            session(Some("ARCTIC loader\nsecond line")),
            card(
                "ARCTIC loader · PR 1 is ready for review: #2339",
                Some(from.clone()),
            ),
        ),
        (
            session(None),
            card(
                "session 1f64ce0c · PR 1 is ready for review: #2339",
                Some(from.clone()),
            ),
        ),
        (
            Some(MessageOrigin::rho(RhoNotice::Notification)),
            card(
                "rho · PR 1 is ready for review: #2339",
                Some("from rho".to_owned()),
            ),
        ),
        (
            Some(MessageOrigin::rho(RhoNotice::Unknown)),
            card(
                "rho · PR 1 is ready for review: #2339",
                Some("from rho".to_owned()),
            ),
        ),
        (
            Some(MessageOrigin::Unknown),
            card("PR 1 is ready for review: #2339", None),
        ),
    ];
    let messages = vec![
        DiscordMessage::new("matt", "it went\nmissing", /*bot*/ true),
        DiscordMessage::new("john", "@matt-rho which PR?", /*bot*/ false),
    ];
    let discord = MessageOrigin::discord(
        "3", "john", "agents", messages, /*older_left_out*/ true,
    );
    let from_discord = Shown::Card {
        title: "john in #agents · @matt-rho which PR?".to_owned(),
        subtitle: Some("from john on Discord (3)".to_owned()),
        body:
            "(older messages left out)\nmatt (bot): it went\n  missing\njohn: @matt-rho which PR?"
                .to_owned(),
    };
    let place = BotChannelName::new("7", "agents");
    let asker = BotAsker::new("3", "john", place);
    let task = DiscordMessage::new("matt-rho", "Fix the reconnect.", /*bot*/ true);
    let to_lead = MessageOrigin::discord(
        "3",
        "john",
        "agents",
        vec![task.clone()],
        /*older_left_out*/ false,
    );
    let work = MessageOrigin::approved_work(asker, task);
    let of_work = Shown::Card {
        title: "john in #agents · Fix the reconnect.".to_owned(),
        subtitle: Some("asked for by john on Discord (3), approved by you".to_owned()),
        body: "matt-rho (bot): Fix the reconnect.".to_owned(),
    };
    let of_lead = Shown::Card {
        title: "john in #agents · Fix the reconnect.".to_owned(),
        subtitle: Some("asked for by john on Discord".to_owned()),
        body: "matt-rho (bot): Fix the reconnect.".to_owned(),
    };
    let asked = DiscordMessage::new("robot", "@matt-rho is CI green?", /*bot*/ true);
    let by_bot = MessageOrigin::discord(
        "8",
        "robot",
        "agents",
        vec![asked],
        /*older_left_out*/ false,
    );
    let from_bot = Shown::Card {
        title: "robot in #agents · @matt-rho is CI green?".to_owned(),
        subtitle: Some("from robot on Discord (8)".to_owned()),
        body: "robot (bot): @matt-rho is CI green?".to_owned(),
    };
    let discord = [
        (Some(discord), from_discord),
        (Some(by_bot), from_bot),
        (Some(work), of_work),
        (Some(to_lead), of_lead),
    ];
    let cases = cases.into_iter().chain(discord);
    for (origin, expected) in cases {
        assert_eq!(
            shown(user_view(text.to_owned(), origin.as_ref())),
            expected,
            "{origin:?}"
        );
    }
}
