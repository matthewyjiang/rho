//! Whole surfaces for a replay that starts partway through a session: a
//! window, or a page of its history.
//!
//! A surface is made by one `ui` call and changed by later ones, so a client
//! that gets only the later ones has nothing to change. The first call such
//! a replay shows a surface in therefore carries the surface whole, as it
//! stood after that call, in place of the call's own messages.

use std::{collections::HashMap, sync::Arc};

use rho_protocol::{SessionEvent as WireEvent, ToolCallId, ToolCallUpdate, ToolContent};
use serde_json::Value;

use super::{SavedTranscript, SavedTurn};
use crate::tools::ui::WholeSurface;

/// Makes the surfaces of one replay whole, given its events in order.
#[derive(Clone)]
pub(crate) struct WholeSurfaces {
    /// The saved transcript's turns, whose calls hold what they showed.
    turns: Vec<Arc<SavedTurn>>,
    /// The first call the replay showed each surface in, by surface.
    first: HashMap<String, FirstCall>,
}

#[derive(Clone)]
struct FirstCall {
    call: ToolCallId,
    /// What every event of the call carries in place of its own messages;
    /// `None` when those need nothing from before the call.
    messages: Option<Vec<Value>>,
}

impl SavedTranscript {
    /// For a replay that starts anywhere in this transcript, or after it.
    pub(crate) fn whole_surfaces(&self) -> WholeSurfaces {
        WholeSurfaces {
            turns: self.turns.clone(),
            first: HashMap::new(),
        }
    }
}

impl WholeSurfaces {
    /// `event`, the replay's next, with its surface whole; `None` when it
    /// goes as it is.
    pub(crate) fn complete(&mut self, event: &WireEvent) -> Option<WireEvent> {
        let WireEvent::ToolCall(update) = event else {
            return None;
        };
        let content = update.content.as_ref()?;
        let (place, surface, messages) =
            content
                .iter()
                .enumerate()
                .find_map(|(place, item)| match item {
                    ToolContent::Surface { surface, messages } => Some((place, surface, messages)),
                    _ => None,
                })?;
        if !self.first.contains_key(surface) {
            let first = FirstCall {
                call: update.id.clone(),
                messages: self.whole_after(&update.id, surface, messages),
            };
            self.first.insert(surface.clone(), first);
        }
        let first = self.first.get(surface)?;
        let whole = first
            .messages
            .as_ref()
            .filter(|_| first.call == update.id)?;
        let mut content = content.clone();
        content[place] = ToolContent::Surface {
            surface: surface.clone(),
            messages: whole.clone(),
        };
        Some(WireEvent::tool_call(ToolCallUpdate {
            content: Some(content),
            ..(**update).clone()
        }))
    }

    /// The messages that build `surface` as it stood after `call`, which
    /// showed it with `messages`: only its deletion when the call left none.
    /// `None` when `messages` start it anew themselves, or nothing before
    /// them made it.
    fn whole_after(
        &self,
        call: &ToolCallId,
        surface: &str,
        messages: &[Value],
    ) -> Option<Vec<Value>> {
        if messages
            .first()
            .is_some_and(|first| creates(first) || deletes(first))
        {
            return None;
        }
        // Newest first.
        let calls = self
            .turns
            .iter()
            .rev()
            .flat_map(|turn| turn.calls.iter().rev())
            .filter_map(|call| Some((&call.id, call.surface.as_deref()?)))
            .filter(|(_, shown)| shown.surface == surface);
        // A call of the turn under way comes after every saved one.
        let saved = calls.clone().any(|(id, _)| id == call);
        let mut shaped = vec![messages];
        for (_, shown) in calls
            .skip_while(|(id, _)| saved && *id != call)
            .skip(usize::from(saved))
        {
            shaped.push(&shown.messages);
            if shown.messages.iter().any(creates) {
                let left = WholeSurface::folded(shaped.into_iter().rev().flatten());
                return Some(match left {
                    Some(whole) => vec![whole.into_message()],
                    None => messages.iter().filter(|m| deletes(m)).cloned().collect(),
                });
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
