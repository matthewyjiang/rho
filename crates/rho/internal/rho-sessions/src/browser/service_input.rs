//! A person's input to the session's tabs, with their mouse moves and wheel
//! events merged.
//!
//! The browser answers a move after the page's next frame, 16.5 ms apart at
//! 60 Hz, and a wheel event after about two, p50 33 ms while the page
//! scrolls (chrome-headless-shell 158). A hand sends both faster than that,
//! and a connection runs its input one request at a time, so unmerged they
//! queued: a second of moving put a click 0.8 s behind, and scrolling at 60
//! events a second put the view 1.8 s behind.
//!
//! So a move and a wheel event are answered as soon as they are taken, and
//! while the tabs still take earlier input, what comes waits merged: the
//! newest move, and one wheel event that adds up those that
//! [join](joined) it. The two wait together, as a hand on a wheel moves the
//! mouse too: the move goes after a wheel event that came before it, even
//! one that others joined since. At most these two wait for the session's
//! tabs, as one person drives them with one pointer. They go together too:
//! were each to go alone, a move would find a new wheel event to go after
//! every time, and reach the page only once the scrolling stops.
//!
//! Anything else keeps its place. Other input, a wheel event that cannot
//! join the one waiting, a navigation and a tab action send what waits
//! first, so a press lands on the page as the person scrolled it and no
//! wheel event reaches the page after. What still waits when the person's
//! turn ends, as they hand the browser back, another takes it over or their
//! client leaves, is dropped, as it is when the browser closes: the turn
//! ends at once, and nothing of it reaches the page in the next. Input that
//! waited and then fails, its tab closed meanwhile, goes unreported: it was
//! answered.
//!
//! The page's cursor after each mouse input goes to the watches of its
//! tab ([`SessionBrowser::point`]).

use super::{lock, SessionBrowser};
use crate::browser::drive::{PersonTabs, Refused};
use crate::browser::watch::Pointer;
use rho_protocol::{BrowserCursor, BrowserInput, BrowserMouseAction};
use std::sync::{Arc, Mutex};
use tokio::sync::MutexGuard;

/// How far from a waiting wheel event, in CSS pixels, another may be and
/// still join it: Chrome's own bound for wheel events of one scroll
/// (`kWheelLatchingSlopRegion`, 158), all of which go to the scroller under
/// the first. A hand that drifts further while it turns the wheel, or goes
/// on to a scroller beside this one, starts another.
const WHEEL_REACH: f64 = 10.0;

/// The session's merged input: what waits, and one input at a time sent to
/// the tabs.
#[derive(Default)]
pub(super) struct PersonInput {
    waiting: Mutex<Waiting>,
    /// Held while input goes to the tabs. Waiters take it in the order
    /// they came, so input behind what waits goes next.
    sending: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Waiting {
    /// What goes to the tabs next, in order: at most one move and one wheel
    /// event.
    inputs: Vec<Taken>,
    /// Whether a task is sending what waits.
    draining: bool,
}

/// Input taken for a tab.
struct Taken {
    tab: String,
    input: BrowserInput,
    /// [`SessionBrowser::takeovers`] when it came: input that waited past
    /// the person's driving, the agent's turn since or another takeover,
    /// is dropped.
    takeover: u64,
}

impl Waiting {
    /// Merges `next` into what waits, or gives it back if it has to go
    /// after that on its own.
    fn merge(&mut self, next: Taken) -> Result<(), Taken> {
        if is_move(&next.input) {
            self.inputs.retain(|waiting| !is_move(&waiting.input));
        } else if let Some(wheel) = self
            .inputs
            .iter_mut()
            .find(|waiting| !is_move(&waiting.input))
        {
            if wheel.tab != next.tab || wheel.takeover != next.takeover {
                return Err(next);
            }
            let Some(sum) = joined(&wheel.input, &next.input) else {
                return Err(next);
            };
            wheel.input = sum;
            return Ok(());
        }
        self.inputs.push(next);
        Ok(())
    }
}

impl SessionBrowser {
    /// Sends a person's `input` to tab `tab`: a move or a wheel event once
    /// the tabs take input again, merged with those that come meanwhile,
    /// and anything else after what waits.
    pub async fn person_input(&self, tab: String, input: BrowserInput) -> Result<(), Refused> {
        self.driven_by_person()?;
        let merges = is_move(&input) || matches!(input, BrowserInput::Wheel { .. });
        let taken = Taken {
            tab,
            input,
            takeover: self.takeovers(),
        };
        let alone = if merges {
            if !self.shows_tab(&taken.tab) {
                return Err(Refused::NoTab(taken.tab));
            }
            self.merge(taken).err()
        } else {
            Some(taken)
        };
        let sent = match alone {
            None => Ok(()),
            Some(taken) => {
                let (_sending, tabs) = self.after_input().await?;
                self.send(tabs.as_ref(), taken).await
            }
        };
        self.follow_person();
        sent
    }

    /// The session's tabs for an action of the person driving, once they
    /// have taken the input that came before it. No other input goes to
    /// them while the caller keeps the guard.
    pub(super) async fn after_input(
        &self,
    ) -> Result<(MutexGuard<'_, ()>, Arc<dyn PersonTabs>), Refused> {
        let tabs = self.driven_by_person()?;
        let sending = self.input.sending.lock().await;
        let waiting = std::mem::take(&mut lock(&self.input.waiting).inputs);
        self.send_merged(tabs.as_ref(), waiting).await;
        // Again, as another client may have handed the browser back.
        Ok((sending, self.driven_by_person()?))
    }

    /// Closes `tabs`, dropping the input that waits for them. None is on
    /// its way meanwhile, which would open the browser again.
    pub(super) async fn close_dropping_input(&self, tabs: &dyn PersonTabs) {
        let _sending = self.input.sending.lock().await;
        lock(&self.input.waiting).inputs.clear();
        tabs.close().await;
    }

    /// Merges `next` into what waits, and starts sending that if no task
    /// is; or gives `next` back, as [`Waiting::merge`] does.
    fn merge(&self, next: Taken) -> Result<(), Taken> {
        let mut waiting = lock(&self.input.waiting);
        waiting.merge(next)?;
        if !std::mem::replace(&mut waiting.draining, true) {
            let browser = self.clone();
            tokio::spawn(async move { browser.drain().await });
        }
        Ok(())
    }

    /// Sends what waits, until nothing does.
    async fn drain(&self) {
        loop {
            let _sending = self.input.sending.lock().await;
            let inputs = {
                let mut waiting = lock(&self.input.waiting);
                waiting.draining = !waiting.inputs.is_empty();
                std::mem::take(&mut waiting.inputs)
            };
            if inputs.is_empty() {
                return;
            }
            if let Ok(tabs) = self.driven_by_person() {
                self.send_merged(tabs.as_ref(), inputs).await;
            }
        }
    }

    /// Sends `inputs`, taken from what waits, but for those whose turn
    /// ended. They were answered when they came, so a failure has no one to
    /// tell. The caller holds [`PersonInput::sending`].
    async fn send_merged(&self, tabs: &dyn PersonTabs, inputs: Vec<Taken>) {
        if inputs.is_empty() {
            return;
        }
        // An agent's call may hold the tabs from before the person took
        // over until after they hand back: waited for here, so that input
        // behind it finds its turn ended. None holds them later in the turn.
        tabs.fit().await;
        for taken in inputs {
            if !self.turn_lasts(taken.takeover) {
                continue;
            }
            if let Err(refused) = self.send(tabs, taken).await {
                tracing::debug!(target: "rho_coding_agent::browser::service::input", ?refused, "a person's merged input did not reach the tab");
            }
        }
    }

    /// Whether the person who took the browser over as takeover `takeover`
    /// still drives it.
    pub(crate) fn turn_lasts(&self, takeover: u64) -> bool {
        let control = lock(&self.control);
        control.person.is_some() && control.takeovers == takeover
    }

    /// Sends `taken` to its tab, then points the tab's watches at the
    /// page's cursor there.
    async fn send(&self, tabs: &dyn PersonTabs, taken: Taken) -> Result<(), Refused> {
        let Taken {
            tab,
            input,
            takeover,
        } = taken;
        if let Some(cursor) = tabs.input(tab.clone(), input, takeover).await? {
            self.point(&tab, takeover, cursor);
        }
        Ok(())
    }

    /// Points the watches of tab `tab` at `cursor`, unless the person of
    /// takeover `takeover` no longer drives. A cursor equal to the
    /// session's pointer wakes no watch.
    fn point(&self, tab: &str, takeover: u64, cursor: BrowserCursor) {
        // Held across the check and the send, so a hand-over's reset never
        // lands between them to be overwritten by a cursor of its turn.
        let control = lock(&self.control);
        if control.person.is_none() || control.takeovers != takeover {
            return;
        }
        let Some(target) = self.target_of(tab) else {
            return;
        };
        let next = Some(Pointer { target, cursor });
        self.pointer.send_if_modified(|pointer| {
            let changed = *pointer != next;
            *pointer = next;
            changed
        });
    }
}

/// Whether `input` only moves the pointer, not an action a newer protocol
/// adds.
fn is_move(input: &BrowserInput) -> bool {
    matches!(
        input,
        BrowserInput::Mouse {
            action: BrowserMouseAction::Moved,
            ..
        }
    )
}

/// The wheel event that scrolls as `first` and then `next` do, where
/// `first` is, if they are one scroll: less than [`WHEEL_REACH`] apart, with
/// the same modifiers held and neither axis reversed. Up 100 then down 100
/// at the top of a page ends at 100, and their sum would not.
fn joined(first: &BrowserInput, next: &BrowserInput) -> Option<BrowserInput> {
    let BrowserInput::Wheel {
        x,
        y,
        dx,
        dy,
        modifiers,
    } = first
    else {
        return None;
    };
    let BrowserInput::Wheel {
        x: next_x,
        y: next_y,
        dx: next_dx,
        dy: next_dy,
        modifiers: next_modifiers,
    } = next
    else {
        return None;
    };
    let near = (next_x - x).hypot(next_y - y) < WHEEL_REACH;
    let reversed = dx * next_dx < 0.0 || dy * next_dy < 0.0;
    (near && !reversed && modifiers == next_modifiers).then(|| BrowserInput::Wheel {
        x: *x,
        y: *y,
        dx: dx + next_dx,
        dy: dy + next_dy,
        modifiers: *modifiers,
    })
}

#[cfg(test)]
#[path = "service_input_tests.rs"]
mod tests;
