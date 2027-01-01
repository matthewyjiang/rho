//! The private chat with the machine's bot.

use anyhow::Result;

use super::{release_fixture, DEFAULT_SIZE, STARTUP, STREAM};
use crate::{
    env::IsolatedHome,
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, Step},
};

/// What the empty composer says while no turn runs.
const IDLE: &str = "Message Pip";
/// The bot's text in the turn that the ended task began.
const NOTE: &str = "fixture response: [process";
/// The card of the reminder that the turn sent nothing.
const REMINDER: &str = "Reminded";
/// The bot's text after it.
const AFTER_REMINDER: &str = "fixture response: [Rho]";
const UNSENT: &str = "not sent as a message";

/// Saves a bot as the daemon does, for the chat to open.
fn save_bot(home: &IsolatedHome, bot: &str) -> Result<()> {
    let daemon = home.rho_home().join("daemon");
    // Private, or the daemon refuses it.
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&daemon)?;
    Ok(std::fs::write(daemon.join("bot.json"), bot)?)
}

fn end_task(harness: &mut PtyHarness) -> Result<()> {
    release_fixture(harness, ".rho-fixture-end-task")
}

fn wait_for_note(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_screen("the ended task's turn, with its text", STREAM, |screen| {
        screen.contains_text(NOTE) && screen.contains_text(IDLE)
    })
}

/// The turn whose bot was reminded is over, and it shows, with the details.
fn wait_for_silence(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_screen("the reminded turn, with its text", STREAM, |screen| {
        [REMINDER, AFTER_REMINDER, IDLE]
            .iter()
            .all(|text| screen.contains_text(text))
    })
}

// Covers: the bot's text in a turn that a finished task began shown among the
// messages of its chat, or lost from the details; and the reminder that it
// sent nothing, or what it wrote after that, shown to the person.
// Owner: interactive TUI
pub(super) const SCENARIO: Scenario = Scenario::new(
    "bot_chat_silent_turns",
    "Keep what the bot wrote in a turn of its own among the details of its chat",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: IDLE,
            timeout: STARTUP,
        },
        Step::Phase("answered"),
        // The task works in the chat's folder, not in the terminal's.
        Step::SubmitText(
            r#"fixture tools call [{"tool":"message_channel","arguments":{"text":"On it."}},{"tool":"process","arguments":{"action":"start","command":"until [ -e $HOME/../workspace/.rho-fixture-end-task ]; do sleep 0.05; done"}}]"#,
        ),
        Step::WaitText {
            text: "On it.",
            timeout: STREAM,
        },
        // Ended within the turn, its result would reach the model there.
        Step::WaitText {
            text: IDLE,
            timeout: STREAM,
        },
        Step::Phase("task_ended_with_details"),
        Step::Key(Key::Ctrl('o')),
        Step::Custom(end_task),
        Step::Custom(wait_for_note),
        Step::Phase("task_ended"),
        Step::Key(Key::Ctrl('o')),
        Step::WaitTextGone {
            text: NOTE,
            timeout: STREAM,
        },
        Step::AssertTextGone(UNSENT),
        Step::Phase("silent_after_reminder_with_details"),
        Step::Key(Key::Ctrl('o')),
        Step::SubmitText("ok, thanks"),
        Step::Custom(wait_for_silence),
        Step::Phase("silent_after_reminder"),
        Step::Key(Key::Ctrl('o')),
        Step::WaitTextGone {
            text: AFTER_REMINDER,
            timeout: STREAM,
        },
        Step::AssertTextGone(REMINDER),
        Step::AssertTextGone(UNSENT),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_args(&["bot", "chat"])
.with_setup(|home| save_bot(home, r#"{"bot":{"name":"Pip","face":"cat"}}"#));

fn two_bots(home: &IsolatedHome) -> Result<()> {
    let first = serde_json::json!({
        "id":"1cb2b74c-7c12-489a-953a-90e2b977351c",
        "bot":{"name":"embot","face":"cat","discord":{
            "application":"9","account":"2","owner":{"id":"1","name":"matt"},
            "channels":{"100": {
                "name":"rho-development", "server":{"id":"50","name":"Lab"}, "accounts":{"3":{"name":"Robin","bot":false,"level":"ask"}},
                "can_read":[home.workspace], "web_access":true, "noticed":"1", "waiting":[], "talk":null, "earlier":[],
                "answering":null, "to_say":[], "limits":{"bot_turns":0,"told_bots":false}
            }}
        }}
    });
    save_bot(home, &first.to_string())?;
    let id = "4a3e31b6-39b2-4627-bdab-72059576722a";
    let file = home
        .rho_home()
        .join("daemon")
        .join(format!("bot-{id}.json"));
    let bot = serde_json::json!({"id": id, "bot": {"name": "moon bot", "face": "cloud"}});
    Ok(std::fs::write(file, bot.to_string())?)
}

// Covers: the bare command lists instead of opening the selected bot, or
// the picker leaves the terminal unable to take input in the chat.
// Owner: interactive TUI
pub(super) const PICK: Scenario = Scenario::new(
    "bot_pick",
    "Choose a bot and continue in its chat",
    DEFAULT_SIZE,
    &[
        Step::Phase("bots"),
        Step::WaitText {
            text: "+ New bot",
            timeout: STARTUP,
        },
        Step::AssertText("embot"),
        Step::AssertText("moon bot"),
        Step::Phase("chat"),
        Step::Key(Key::Down),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Message moon bot",
            timeout: STARTUP,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_args(&["bot"])
.with_setup(two_bots);

// Covers: editing a face from a name prefix must return to the selected
// bot's settings with the saved face, without entering a chat.
// Owner: interactive TUI
pub(super) const SETTINGS: Scenario = Scenario::new(
    "bot_settings",
    "Edit a bot's face from its settings",
    DEFAULT_SIZE,
    &[
        Step::Phase("settings"),
        Step::WaitText {
            text: "embot · Settings",
            timeout: STARTUP,
        },
        Step::AssertText("Cat"),
        Step::Phase("face"),
        Step::Key(Key::Down),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Bunny",
            timeout: STARTUP,
        },
        Step::Phase("saved"),
        Step::Key(Key::Down),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "embot · Settings",
            timeout: STARTUP,
        },
        Step::AssertText("Bunny"),
        Step::Phase("channel"),
        Step::TypeIntoField("rho-development"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "Ask before posting",
            timeout: STARTUP,
        },
        Step::Phase("back"),
        Step::Key(Key::Esc),
        Step::WaitText {
            text: "embot · Settings",
            timeout: STARTUP,
        },
        Step::Key(Key::Esc),
        Step::WaitExit { timeout: STARTUP },
    ],
    /*smoke*/ false,
)
.with_args(&["bot", "settings", "EMB"])
.with_setup(two_bots);

// Covers: inserting a reaction after the user's row was already painted must
// remove the spacer there, but keep it before the bot's next message.
// Owner: interactive TUI
pub(super) const REACTION: Scenario = Scenario::new(
    "bot_chat_reaction",
    "Keep a reaction under the right-hand message, also after reflow",
    DEFAULT_SIZE,
    &[
        Step::WaitText {text: IDLE, timeout: STARTUP},
        Step::Phase("reaction"),
        Step::SubmitText(r#"fixture tools call [{"tool":"react","arguments":{"emoji":"👍"}},{"tool":"message_channel","arguments":{"text":"Ready for review."}}]"#),
        Step::Custom(wait_for_reaction),
        Step::Phase("narrow"),
        Step::Resize {rows: DEFAULT_SIZE.rows, cols: 60},
        Step::Custom(wait_for_reaction),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_args(&["bot"])
.with_setup(|home| save_bot(home, r#"{"bot":{"name":"Pip","face":"cat"}}"#));

fn wait_for_reaction(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_screen(
        "reaction below the prompt and answer on the left",
        STREAM,
        |screen| {
            let middle = usize::from(screen.cols()) / 2;
            screen.rows_text().windows(5).any(|rows| {
                rows[0].trim_end().ends_with(']')
                    && rows[1].trim().starts_with('▀')
                    && rows[2].trim() == "👍"
                    && rows[2].find('👍').is_some_and(|column| column > middle)
                    && rows[3].trim().starts_with('▄')
                    && rows[4].trim() == "Ready for review."
                    && rows[4].find("Ready").is_some_and(|column| column < middle)
            })
        },
    )
}
