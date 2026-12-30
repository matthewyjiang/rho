//! The surfaces a `codemode` script's `ui` calls showed, live and replayed.
//!
//! A client takes one surface from a call and applies it once, so each goes
//! out as a `ui` call of its own beside the script's. Only a call that
//! showed a surface does: the script's card tells of the rest.

use std::{collections::BTreeMap, sync::Arc};

use rho_protocol::{
    display::{Presentation, ToolCardStatus},
    SessionEvent as WireEvent, ToolCallId, ToolCallUpdate, ToolKind, ToolStatus,
};
use rho_sdk::tool::ToolMetadata;

use super::{header_title, status_update};
use crate::{
    app::interactive_presenter::surface_card,
    session::tree::ShownSurface,
    tools::ui::{surface_item, ReportedSurface},
};

/// Where a script's `ui` call that showed a surface stands. How its wait
/// ended is for the script's result to say, so one that stopped waiting is
/// `Shown` too, live as replayed.
#[derive(Clone, Copy)]
pub(super) enum ScriptSurfaceState {
    /// It waits for the user to act on the surface.
    Waiting,
    Shown,
}

/// The `ui` call of a script that showed `shown`, as clients are sent it.
pub(super) fn script_surface(shown: &ShownSurface, state: ScriptSurfaceState) -> WireEvent {
    let (status, card) = match state {
        ScriptSurfaceState::Waiting => (ToolStatus::InProgress, ToolCardStatus::Running),
        ScriptSurfaceState::Shown => (ToolStatus::Completed, ToolCardStatus::Ok),
    };
    let card = surface_card(&shown.surface, card);
    WireEvent::tool_call(ToolCallUpdate {
        title: header_title(card.header.clone()),
        kind: Some(ToolKind::Other),
        content: Some(vec![surface_item(shown)]),
        display: Some(Presentation::Card(card)),
        ..status_update(ToolCallId::new(&shown.call), Some(status))
    })
}

/// The surfaces of a run's scripts whose calls wait. Clients get a surface as
/// its call reports it, and again when that call stops waiting.
#[derive(Default)]
pub(super) struct ScriptSurfaces {
    /// By the waiting call's id, each with the script it is of.
    waiting: BTreeMap<String, (String, Arc<ShownSurface>)>,
}

impl ScriptSurfaces {
    /// What call `call`'s progress `metadata` says a script's call showed.
    pub(super) fn reported(&mut self, call: &str, metadata: &ToolMetadata) -> Option<WireEvent> {
        let ReportedSurface { waiting, shown } = ReportedSurface::of(metadata)?;
        if shown.call == call {
            return None;
        }
        if !waiting {
            self.waiting.remove(&shown.call);
            return Some(script_surface(&shown, ScriptSurfaceState::Shown));
        }
        let event = script_surface(&shown, ScriptSurfaceState::Waiting);
        self.waiting
            .insert(shown.call.clone(), (call.to_owned(), shown));
        Some(event)
    }

    /// Script `script` ended, and with it the waits of its calls.
    pub(super) fn finished(&mut self, script: &str) -> Vec<WireEvent> {
        let (ended, waiting) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|(_, (of, _))| of == script);
        self.waiting = waiting;
        Self::complete(ended)
    }

    /// The run ended, and with it every script.
    pub(super) fn clear(&mut self) -> Vec<WireEvent> {
        Self::complete(std::mem::take(self).waiting)
    }

    fn complete(ended: BTreeMap<String, (String, Arc<ShownSurface>)>) -> Vec<WireEvent> {
        ended
            .into_values()
            .map(|(_, shown)| script_surface(&shown, ScriptSurfaceState::Shown))
            .collect()
    }
}
