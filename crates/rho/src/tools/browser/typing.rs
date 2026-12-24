//! `type` and `key`: the keys go out one at a time, each once [`Keyboard`]
//! says that they still go where the agent types.

use super::actions::{settle, Done};
use super::keys::{self, Chord, Typed};
use super::recipient::{Asks, Keyboard};
use super::tabs::OpenTab;
use rho_browser::cdp::input::{InsertText, Modifiers};
use rho_sdk::tool::ToolError;

/// Types `text` at the page's focus.
pub(super) async fn type_text(
    open: &mut OpenTab,
    text: &str,
    asks: Asks<'_>,
) -> Result<Done, ToolError> {
    let watch = open.watch();
    let mut keyboard = Keyboard::new(asks);
    let count = text.chars().count();
    let mut typed = 0;
    for step in keys::typing(text) {
        let characters = match &step {
            Typed::Key(_) => 1,
            Typed::Text(text) => text.chars().count(),
        };
        let sent = async {
            keyboard.ready(open).await?;
            match step {
                Typed::Key(key) => {
                    let chord = Chord {
                        modifiers: Modifiers::NONE,
                        key,
                    };
                    press(open, &chord).await
                }
                Typed::Text(text) => open.call(&InsertText { text }).await.map(drop),
            }
        };
        sent.await
            .map_err(|error| stopped(&error, "Typed", typed, count, "characters"))?;
        typed += characters;
    }
    let done = format!("Typed {count} characters.");
    settle(open, watch, done, keyboard.frame()).await
}

/// Presses `chords` in turn, `repeat` times over. `text` is how the model
/// wrote them.
pub(super) async fn press_keys(
    open: &mut OpenTab,
    text: &str,
    chords: &[Chord],
    repeat: u8,
    asks: Asks<'_>,
) -> Result<Done, ToolError> {
    let watch = open.watch();
    let mut keyboard = Keyboard::new(asks);
    let count = chords.len() * usize::from(repeat);
    for (pressed, chord) in chords.iter().cycle().take(count).enumerate() {
        let sent = async {
            keyboard.ready(open).await?;
            press(open, chord).await
        };
        sent.await
            .map_err(|error| stopped(&error, "Pressed", pressed, count, "keys"))?;
    }
    let times = match repeat {
        1 => String::new(),
        repeat => format!(" {repeat} times"),
    };
    let done = format!("Pressed {text}{times}.");
    settle(open, watch, done, keyboard.frame()).await
}

/// `error`, which ended a call after `count` of its `total` `things`. It says
/// how many, never which: the text may be a password.
fn stopped(error: &ToolError, did: &str, count: usize, total: usize, things: &str) -> ToolError {
    let done = match count {
        0 => format!("{did} nothing."),
        count => format!("{did} {count} of {total} {things}, then stopped."),
    };
    ToolError::new(error.kind(), format!("{done} {}", error.message()))
}

/// Presses `chord`: its modifiers down in order, the key, then the
/// modifiers up in reverse.
async fn press(open: &OpenTab, chord: &Chord) -> Result<(), ToolError> {
    let held: Vec<_> = keys::held(chord.modifiers).collect();
    let mut modifiers = Modifiers::NONE;
    for (modifier, key) in &held {
        modifiers = modifiers.with(*modifier);
        open.call(&key.down(modifiers)).await?;
    }
    open.call(&chord.key.down(modifiers)).await?;
    open.call(&chord.key.up(modifiers)).await?;
    for (modifier, key) in held.iter().rev() {
        modifiers = modifiers.without(*modifier);
        open.call(&key.up(modifiers)).await?;
    }
    Ok(())
}
