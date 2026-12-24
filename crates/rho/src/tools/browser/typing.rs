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
    asks: &Asks<'_>,
) -> Result<Done, ToolError> {
    let watch = open.watch();
    let mut keyboard = Keyboard::new(asks);
    let count = text.chars().count();
    let steps = keys::typing(text);
    let total = steps.iter().map(characters).sum();
    let mut typed = 0;
    for step in steps {
        let progress = Progress {
            did: "Typed",
            count: typed,
            total,
            things: "characters",
        };
        typed += characters(&step);
        keyboard
            .ready(open)
            .await
            .map_err(|error| progress.stopped(&error))?;
        let sent = match step {
            Typed::Key(key) => {
                let chord = Chord {
                    modifiers: Modifiers::NONE,
                    key,
                };
                press(open, &chord).await
            }
            Typed::Text(text) => open.call(&InsertText { text }).await.map(drop),
        };
        sent.map_err(|error| progress.unsure(&error))?;
    }
    let done = format!("Typed {count} characters.");
    settle(open, watch, done, keyboard.frame()).await
}

/// How many characters `step` types; a line break of two counts as one.
fn characters(step: &Typed) -> usize {
    match step {
        Typed::Key(_) => 1,
        Typed::Text(text) => text.chars().count(),
    }
}

/// Presses `chords` in turn, `repeat` times over. `text` is how the model
/// wrote them.
pub(super) async fn press_keys(
    open: &mut OpenTab,
    text: &str,
    chords: &[Chord],
    repeat: u8,
    asks: &Asks<'_>,
) -> Result<Done, ToolError> {
    let watch = open.watch();
    let mut keyboard = Keyboard::new(asks);
    let count = chords.len() * usize::from(repeat);
    for (pressed, chord) in chords.iter().cycle().take(count).enumerate() {
        let progress = Progress {
            did: "Pressed",
            count: pressed,
            total: count,
            things: "keys",
        };
        keyboard
            .ready(open)
            .await
            .map_err(|error| progress.stopped(&error))?;
        press(open, chord)
            .await
            .map_err(|error| progress.unsure(&error))?;
    }
    let times = match repeat {
        1 => String::new(),
        repeat => format!(" {repeat} times"),
    };
    let done = format!("Pressed {text}{times}.");
    settle(open, watch, done, keyboard.frame()).await
}

/// How far a call got, for the reply when it fails. It says how many, never
/// which: the text may be a password.
struct Progress {
    did: &'static str,
    count: usize,
    total: usize,
    things: &'static str,
}

impl Progress {
    /// `error`, which came before the next one was sent.
    fn stopped(&self, error: &ToolError) -> ToolError {
        let Self {
            did,
            count,
            total,
            things,
        } = self;
        let done = match count {
            0 => format!("{did} nothing."),
            count => format!("{did} {count} of {total} {things}, then stopped."),
        };
        ToolError::new(error.kind(), format!("{done} {}", error.message()))
    }

    /// `error`, which came while the next one was sent.
    fn unsure(&self, error: &ToolError) -> ToolError {
        let Self {
            did,
            count,
            total,
            things,
        } = self;
        let done = format!("{did} {count} of {total} {things}, and maybe the next.");
        ToolError::new(error.kind(), format!("{done} {}", error.message()))
    }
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
