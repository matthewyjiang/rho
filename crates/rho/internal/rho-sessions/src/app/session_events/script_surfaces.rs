//! The surfaces a `codemode` script's `ui` calls showed, live and replayed.
//!
//! A client takes one surface from a call and applies it once, so each goes
//! out as a `ui` call of its own beside the script's, in a Rho session
//! ([`super::LiveEvents`]) and in the journal of a session whose agent rho
//! serves its tools. Only a call that
//! showed a surface does: the script's card tells of the rest.

use std::{collections::BTreeMap, sync::Arc};

use rho_protocol::{
    display::{Presentation, ToolCard, ToolCardStatus},
    SessionEvent as WireEvent, ToolCallId, ToolCallUpdate, ToolContent, ToolKind, ToolStatus,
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
#[derive(Clone, Copy, Debug)]
pub enum ScriptSurfaceState {
    /// It waits for the user to act on the surface.
    Waiting,
    Shown,
}

/// A script's `ui` call that showed a surface, as it stands.
#[derive(Clone, Debug)]
pub struct ScriptSurface {
    shown: Arc<ShownSurface>,
    pub state: ScriptSurfaceState,
}

impl ScriptSurface {
    /// The id of the `ui` call.
    pub fn call(&self) -> &str {
        &self.shown.call
    }

    /// The call's card.
    pub fn card(&self) -> ToolCard {
        card(&self.shown, self.state)
    }

    /// The surface, which the call shows besides its card.
    pub fn content(&self) -> ToolContent {
        surface_item(&self.shown)
    }

    pub(super) fn event(&self) -> WireEvent {
        script_surface(&self.shown, self.state)
    }
}

fn card(shown: &ShownSurface, state: ScriptSurfaceState) -> ToolCard {
    let status = match state {
        ScriptSurfaceState::Waiting => ToolCardStatus::Running,
        ScriptSurfaceState::Shown => ToolCardStatus::Ok,
    };
    surface_card(&shown.surface, status)
}

/// The `ui` call of a script that showed `shown`, as clients are sent it.
pub(super) fn script_surface(shown: &ShownSurface, state: ScriptSurfaceState) -> WireEvent {
    let status = match state {
        ScriptSurfaceState::Waiting => ToolStatus::InProgress,
        ScriptSurfaceState::Shown => ToolStatus::Completed,
    };
    let card = card(shown, state);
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
pub struct ScriptSurfaces {
    /// By the waiting call's id, each with the script it is of.
    waiting: BTreeMap<String, (String, Arc<ShownSurface>)>,
}

impl ScriptSurfaces {
    /// What call `call`'s progress `metadata` says a script's call showed.
    pub fn reported(&mut self, call: &str, metadata: &ToolMetadata) -> Option<ScriptSurface> {
        let ReportedSurface { waiting, shown } = ReportedSurface::of(metadata)?;
        if shown.call == call {
            return None;
        }
        if !waiting {
            self.waiting.remove(&shown.call);
            return Some(ScriptSurface {
                shown,
                state: ScriptSurfaceState::Shown,
            });
        }
        self.waiting
            .insert(shown.call.clone(), (call.to_owned(), Arc::clone(&shown)));
        Some(ScriptSurface {
            shown,
            state: ScriptSurfaceState::Waiting,
        })
    }

    /// Script `script` ended, and with it the waits of its calls.
    pub fn finished(&mut self, script: &str) -> Vec<ScriptSurface> {
        let (ended, waiting) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|(_, (of, _))| of == script);
        self.waiting = waiting;
        Self::complete(ended)
    }

    /// The run ended, and with it every script.
    pub(super) fn clear(&mut self) -> Vec<ScriptSurface> {
        Self::complete(std::mem::take(self).waiting)
    }

    fn complete(ended: BTreeMap<String, (String, Arc<ShownSurface>)>) -> Vec<ScriptSurface> {
        ended
            .into_values()
            .map(|(_, shown)| ScriptSurface {
                shown,
                state: ScriptSurfaceState::Shown,
            })
            .collect()
    }
}
