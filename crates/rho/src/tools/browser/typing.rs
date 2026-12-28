//! `type` and `key`: the keys go out one at a time, each once [`Keyboard`]
//! says that they still go where the agent types.

use super::actions::{settle, Done};
use super::keys::{self, Chord, Typed};
use super::recipient::{Asks, Keyboard};
use super::tabs::OpenTab;
use rho_browser::cdp::input::{InsertText, Modifiers};
use rho_sdk::tool::ToolError;

/// What a reply adds when a key may have gone elsewhere without a check before
/// it noticing.
const LOST_FOCUS: &str = " The keyboard focus moved to another frame or page meanwhile, so some of it may be missing or have gone there: check the field.";

/// Types `text` at the page's focus.
pub(super) async fn type_text(
    open: &mut OpenTab,
    text: &str,
    asks: &Asks<'_>,
) -> Result<Done, ToolError> {
    let watch = open.watch();
    let mut keyboard = Keyboard::new(asks);
    let steps = keys::typing(text);
    let total: usize = steps.iter().map(characters).sum();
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
            .map_err(|error| progress.stopped(&error, keyboard.lost))?;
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
        sent.map_err(|error| progress.unsure(&error, keyboard.lost))?;
    }
    // Before what the text set off, which may move the focus on.
    keyboard.holds().await;
    let done = match keyboard.lost {
        false => format!("Typed {total} characters."),
        true => format!("Sent {total} characters.{LOST_FOCUS}"),
    };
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
            .map_err(|error| progress.stopped(&error, keyboard.lost))?;
        press(open, chord)
            .await
            .map_err(|error| progress.unsure(&error, keyboard.lost))?;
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
    /// `error`, which came before the next one was sent; `lost` is
    /// [`Keyboard::lost`].
    fn stopped(&self, error: &ToolError, lost: bool) -> ToolError {
        match self.count {
            0 => self.failed(error, lost, " nothing."),
            count => {
                let sent = format!(" {count} of {} {}, then stopped.", self.total, self.things);
                self.failed(error, lost, &sent)
            }
        }
    }

    /// `error`, which came while the next one was sent.
    fn unsure(&self, error: &ToolError, lost: bool) -> ToolError {
        let Self {
            count,
            total,
            things,
            ..
        } = self;
        let sent = format!(" {count} of {total} {things}, and maybe the next.");
        self.failed(error, lost, &sent)
    }

    fn failed(&self, error: &ToolError, lost: bool, sent: &str) -> ToolError {
        let (did, lost) = match lost {
            false => (self.did, ""),
            true => ("Sent", LOST_FOCUS),
        };
        ToolError::new(
            error.kind(),
            format!("{did}{sent} {}{lost}", error.message()),
        )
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
    open.call(&keys::dispatch(chord.key.down(modifiers)))
        .await?;
    open.call(&chord.key.up(modifiers)).await?;
    for (modifier, key) in held.iter().rev() {
        modifiers = modifiers.without(*modifier);
        open.call(&key.up(modifiers)).await?;
    }
    Ok(())
}
