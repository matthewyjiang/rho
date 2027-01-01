//! Whole surfaces for a client that starts partway through a session: one a
//! window cut off from its start, or one reading a page of its history.
//!
//! A surface is made by one `ui` call and changed by later ones, so a client
//! that gets only the later ones has nothing to change. The first call that
//! shows such a client a surface therefore carries the surface whole, as it
//! stood after that call, in place of the call's own messages: in the replay
//! or the page ([`WholeSurfaces`]), else in the live events that follow the
//! replay ([`OwedSurfaces`]).

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use rho_protocol::{
    Seq, SessionEvent as WireEvent, StreamEvent, ToolCallId, ToolCallUpdate, ToolContent,
    ToolStatus,
};
use serde_json::Value;

use super::{OpenedCall, SavedTranscript, SavedTurn};
use crate::tools::ui::{deletion, whole_surface};

/// The surfaces the saved turns' calls showed, to make surfaces whole from.
#[derive(Clone)]
pub struct SavedSurfaces(Arc<[Arc<SavedTurn>]>);

/// Makes the surfaces of one replay's saved events whole, in order.
pub struct WholeSurfaces {
    saved: SavedSurfaces,
    known: BTreeSet<String>,
    /// The first call the replay showed each surface in, by surface.
    first: HashMap<String, FirstCall>,
}

struct FirstCall {
    call: ToolCallId,
    /// What every event of the call carries in place of its own messages;
    /// `None` when those need nothing from before the call.
    messages: Option<Vec<Value>>,
}

/// The surfaces a window omitted or a resuming client still lacks,
/// each owed to it whole with the first live call that shows it.
///
/// Empty for any other client, and it only ever empties.
#[derive(Debug, Default)]
pub struct OwedSurfaces {
    owed: HashMap<String, Option<LivePrefix>>,
    /// Repeat a whole surface through the end of its call. `None` marks a
    /// call shown before the cursor: clients ignore its duplicate messages,
    /// so its result must not consume what the next distinct call owes.
    running: HashMap<ToolCallId, Option<Vec<Value>>>,
}

/// The unsaved part of a missing surface at resume, which the live buffer
/// may evict before the next update. If a save has caught up by then, read
/// the saved part only up to `first`.
#[derive(Debug)]
struct LivePrefix {
    first: ToolCallId,
    messages: Vec<Value>,
}

/// Where a replay's events last show each surface, by surface.
#[derive(Debug, Default)]
pub(super) struct ShownSurfaces {
    last: HashMap<String, LastShown>,
    /// The calls recorded, until the transcript takes the surfaces.
    calls: HashSet<ToolCallId>,
}

#[derive(Debug)]
struct LastShown {
    /// The event's index in the replay.
    index: usize,
    /// Whether the surface is gone after the last call that showed it. That
    /// call may not be the event's: an earlier one repeats its surface with
    /// its result.
    deleted: bool,
}

impl ShownSurfaces {
    /// Records the surface event `index`, `event`, shows, if any; `index` is
    /// past every index recorded before.
    pub(super) fn record(&mut self, index: usize, event: &WireEvent) {
        if let Some(shown) = Shown::of(event) {
            let deleted = shown.messages.last().is_some_and(deletes);
            let last = self
                .last
                .entry(shown.surface.to_owned())
                .or_insert(LastShown { index, deleted });
            last.index = index;
            if self.calls.insert(shown.update.id.clone()) {
                last.deleted = deleted;
            }
        }
    }

    /// Takes `other`'s surfaces, whose events follow these from `offset` on.
    pub(super) fn append(&mut self, offset: usize, other: Self) {
        self.last
            .extend(other.last.into_iter().map(|(surface, mut last)| {
                last.index += offset;
                (surface, last)
            }));
    }
}

/// What one saved `ui` call showed.
#[derive(Clone)]
struct SavedCall<'a> {
    call: &'a str,
    surface: &'a str,
    messages: &'a [Value],
}

impl OpenedCall {
    /// The `ui` calls clients got for it, in order: itself when it is one,
    /// and those its script made.
    fn shown(&self) -> impl DoubleEndedIterator<Item = SavedCall<'_>> + Clone {
        let own = self.surface.as_deref().map(|shown| SavedCall {
            call: self.id.as_str(),
            surface: &shown.surface,
            messages: &shown.messages,
        });
        let of_script = self.script_surfaces.iter().map(|shown| SavedCall {
            call: &shown.call,
            surface: &shown.surface,
            messages: &shown.messages,
        });
        own.into_iter().chain(of_script)
    }
}

impl SavedTranscript {
    pub fn surfaces(&self) -> SavedSurfaces {
        SavedSurfaces(self.turns.as_slice().into())
    }

    /// The surfaces the session has that no event from the `from`th on
    /// shows, for a client whose replay starts there.
    pub fn owed_surfaces(&self, from: usize, known: &BTreeSet<String>) -> OwedSurfaces {
        let owed = self.surfaces.last.iter();
        let owed =
            owed.filter(|(id, last)| last.index < from && !last.deleted && !known.contains(*id));
        OwedSurfaces {
            owed: owed.map(|(surface, _)| (surface.clone(), None)).collect(),
            ..OwedSurfaces::default()
        }
    }
}

/// The surface item an event carries.
struct Shown<'a> {
    update: &'a ToolCallUpdate,
    content: &'a [ToolContent],
    place: usize,
    surface: &'a str,
    messages: &'a [Value],
}

impl<'a> Shown<'a> {
    fn of(event: &'a WireEvent) -> Option<Self> {
        let WireEvent::ToolCall(update) = event else {
            return None;
        };
        let content = update.content.as_deref()?;
        content.iter().enumerate().find_map(|(place, item)| {
            let ToolContent::Surface { surface, messages } = item else {
                return None;
            };
            Some(Self {
                update,
                content,
                place,
                surface,
                messages,
            })
        })
    }

    /// The event with `messages` in place of its own.
    fn carrying(&self, messages: &[Value]) -> WireEvent {
        let mut content = self.content.to_vec();
        content[self.place] = ToolContent::Surface {
            surface: self.surface.to_owned(),
            messages: messages.to_vec(),
        };
        WireEvent::tool_call(ToolCallUpdate {
            content: Some(content),
            ..self.update.clone()
        })
    }
}

impl WholeSurfaces {
    /// `event`, the replay's next, with its surface whole; `None` when it
    /// goes as it is.
    pub fn complete(&mut self, event: &WireEvent) -> Option<WireEvent> {
        let shown = Shown::of(event)?;
        if self.known.contains(shown.surface) {
            return None;
        }
        let call = &shown.update.id;
        if !self.first.contains_key(shown.surface) {
            let first = FirstCall {
                call: call.clone(),
                messages: self.saved.whole_after(&shown, None),
            };
            self.first.insert(shown.surface.to_owned(), first);
        }
        let first = self.first.get(shown.surface)?;
        let messages = first.messages.as_ref().filter(|_| first.call == *call)?;
        Some(shown.carrying(messages))
    }
}

impl OwedSurfaces {
    /// A result after the cursor can repeat an open before it, even when
    /// both have since been saved. Only unsaved messages need a copy.
    pub fn include_prefix<'a>(
        &mut self,
        prefix: impl Iterator<Item = &'a StreamEvent>,
        saved_through: Seq,
        known: &BTreeSet<String>,
    ) {
        let mut seen = HashSet::new();
        for event in prefix {
            let Some(shown) = Shown::of(&event.event) else {
                continue;
            };
            if known.contains(shown.surface) {
                continue;
            }
            let id = &shown.update.id;
            if finished(shown.update) {
                self.running.remove(id);
            } else {
                self.running.insert(id.clone(), None);
            }
            if event.seq <= saved_through || !seen.insert(id) {
                continue;
            }
            if shown.messages.last().is_some_and(deletes) {
                self.owed.remove(shown.surface);
                continue;
            }
            let prior = self.owed.entry(shown.surface.to_owned()).or_default();
            let prefix = prior.get_or_insert_with(|| LivePrefix {
                first: id.clone(),
                messages: Vec::new(),
            });
            prefix.messages.extend_from_slice(shown.messages);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.owed.is_empty() && self.running.is_empty()
    }

    /// `event`, the next of the turn under way that the client's replay
    /// ends with, as [`WholeSurfaces::complete`] sends a saved one.
    pub fn replayed(&mut self, event: &WireEvent, saved: &SavedSurfaces) -> Option<WireEvent> {
        self.take(event, |shown, prefix| saved.whole_after(shown, prefix))
    }

    /// `event`, the next live one, with its surface whole if the client is
    /// owed it; `None` when it goes as it is. The client may have got the
    /// surface from a page of history, so the messages delete it first.
    pub fn complete(
        &mut self,
        event: &WireEvent,
        saved: impl FnOnce() -> SavedSurfaces,
    ) -> Option<WireEvent> {
        self.take(event, |shown, prefix| {
            let mut whole = saved().whole_after(shown, prefix)?;
            if whole.first().is_some_and(creates) {
                whole.insert(0, deletion(shown.surface));
            }
            Some(whole)
        })
    }

    fn take(
        &mut self,
        event: &WireEvent,
        whole: impl FnOnce(&Shown<'_>, Option<&LivePrefix>) -> Option<Vec<Value>>,
    ) -> Option<WireEvent> {
        if self.is_empty() {
            return None;
        }
        let WireEvent::ToolCall(update) = event else {
            return None;
        };
        let shown = Shown::of(event);
        if let Some(first) = shown
            .as_ref()
            .filter(|_| !self.running.contains_key(&update.id))
        {
            let messages = self
                .owed
                .remove(first.surface)
                .and_then(|prefix| whole(first, prefix.as_ref()));
            if let Some(messages) = messages {
                self.running.insert(update.id.clone(), Some(messages));
            }
        }
        let sent = shown
            .zip(self.running.get(&update.id).and_then(Option::as_ref))
            .map(|(shown, messages)| shown.carrying(messages));
        if finished(update) {
            self.running.remove(&update.id);
        }
        sent
    }
}

fn finished(update: &ToolCallUpdate) -> bool {
    matches!(
        update.status,
        Some(ToolStatus::Completed | ToolStatus::Failed | ToolStatus::Cancelled)
    )
}

impl SavedSurfaces {
    /// For one replay, which starts anywhere in the transcript.
    pub fn replay(&self) -> WholeSurfaces {
        self.replay_except(BTreeSet::new())
    }

    /// Keep changes to a surface the client holds, including unsent text.
    pub fn replay_except(&self, known: BTreeSet<String>) -> WholeSurfaces {
        WholeSurfaces {
            known,
            saved: self.clone(),
            first: HashMap::new(),
        }
    }

    /// The messages that build the surface `shown` as it stood after that
    /// call: only its deletion when the call left none. `None` when the
    /// call's own messages start it anew, nothing before them made it, or it
    /// does not fit a message, as [`whole_surface`] says.
    fn whole_after(&self, shown: &Shown<'_>, prefix: Option<&LivePrefix>) -> Option<Vec<Value>> {
        let call = prefix.map_or(&shown.update.id, |prefix| &prefix.first);
        if shown
            .messages
            .first()
            .is_some_and(|first| creates(first) || deletes(first))
        {
            return None;
        }
        // Newest first.
        let calls = self
            .0
            .iter()
            .rev()
            .flat_map(|turn| turn.calls.iter().rev())
            .flat_map(|call| call.shown().rev())
            .filter(|earlier| earlier.surface == shown.surface);
        // A call of the turn under way comes after every saved one.
        let saved = calls.clone().position(|saved| saved.call == call.as_str());
        let before = saved.map_or(0, |at| at + 1);
        let mut shaped = vec![shown.messages];
        let pending = prefix.map(|prefix| prefix.messages.as_slice());
        let saved = calls.skip(before).map(|call| call.messages);
        for earlier in pending.into_iter().chain(saved) {
            shaped.push(earlier);
            if earlier.iter().any(creates) {
                return whole_surface(shown.surface, shaped.into_iter().rev().flatten());
            }
        }
        None
    }
}

fn creates(message: &Value) -> bool {
    message.get("createSurface").is_some()
}

fn deletes(message: &Value) -> bool {
    message.get("deleteSurface").is_some()
}
