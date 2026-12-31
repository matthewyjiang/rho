//! The card a served call draws, the one a Rho session draws for its call
//! of the same tool, from the same presenter: started from the call's
//! arguments and the tool's start metadata, updated by its progress, and
//! finished by its result. What it shows besides its card is what a Rho
//! session's call shows (`session_events/call_content.rs`): its progress
//! and its result, a `ui` call's A2UI surface while it waits and once it
//! ends, the browser tab a browser call acted on, and what the call
//! links once it ends ([`LinkSources::content`]). Each surface a script's
//! `ui` calls show gets a card of its own, as there ([`ScriptSurfaces`]). A
//! `todo` call draws no
//! card: the checklist, whichever call changed it, shows as the session's
//! plan.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use rho_protocol::ToolContent;
use rho_sdk::{
    model::ToolCall,
    tool::{ToolMetadata, ToolProgress},
    ToolCallId, ToolCompletion,
};
use serde_json::Value;

use rho_other_agents::{acp_runtime::agent_tools::CallCards, cli_runtime::agent_event::ServedCard};
use rho_sessions::{
    app::{
        interactive_presenter::InteractiveToolPresenter,
        session_events::{
            call_content::{finished_content, progress_content, progress_surface},
            Link, LinkSources, ScriptSurface, ScriptSurfaceState, ScriptSurfaces, SentPlan,
        },
    },
    tools::mcp::exported_name::McpToolNames,
};

/// What a session's served cards draw with: its working directory, which
/// the cards show paths relative to, its processes and subagents, which
/// they link, and its checklist, which it shows as its plan.
#[derive(Clone)]
pub(super) struct CardScope {
    pub(super) cwd: PathBuf,
    pub(super) links: LinkSources,
    pub(super) plan: Arc<Mutex<SentPlan>>,
}

/// One served call's card, from its start to its end.
pub(super) struct CallCard {
    /// Draws this call alone, as a Rho session's presenter draws each of
    /// its calls.
    presenter: InteractiveToolPresenter,
    id: ToolCallId,
    cards: CallCards,
    /// Whether the call draws a card: `todo` shows as the plan alone.
    drawn: bool,
    scope: CardScope,
    /// The last surface the call's progress showed, which its end shows
    /// again unless its output names one.
    reported: Option<ToolContent>,
    /// The surfaces the `ui` calls of its script showed, each on a card of
    /// its own.
    script_surfaces: ScriptSurfaces,
    /// What the call links once it ends, if anything.
    link: Option<Link>,
}

impl CallCard {
    /// Draws call `id` of tool `name` starting, with `arguments` and the
    /// tool's start `metadata`, in the session `scope` names.
    pub(super) fn start(
        cards: CallCards,
        scope: CardScope,
        id: ToolCallId,
        name: &str,
        arguments: &Value,
        metadata: ToolMetadata,
    ) -> Self {
        let link = Link::of(name, Some(arguments));
        // rho's own tools, none of an MCP server's.
        let mut presenter =
            InteractiveToolPresenter::new(scope.cwd.clone(), McpToolNames::default());
        presenter.proposed(ToolCall::new(
            id.to_string(),
            name.to_owned(),
            arguments.clone(),
        ));
        let card = presenter
            .started(id.clone(), name.to_owned(), metadata)
            .card;
        let drawn = name != "todo";
        if drawn {
            cards.draw(ServedCard::Started(card));
        } else {
            cards.hide();
        }
        Self {
            presenter,
            id,
            cards,
            drawn,
            scope,
            reported: None,
            script_surfaces: ScriptSurfaces::default(),
            link,
        }
    }

    /// Draws the call's `progress`, with what it shows besides the card.
    pub(super) fn progress(&mut self, progress: &ToolProgress) {
        let card = self.presenter.updated(&self.id, progress).card;
        let surface = progress_surface(self.id.as_str(), progress);
        if surface.is_some() {
            self.reported.clone_from(&surface);
        }
        let content = progress_content(progress, surface);
        self.show_plan();
        self.draw(ServedCard::Updated { card, content });
        if let Some(surface) = self
            .script_surfaces
            .reported(self.id.as_str(), progress.metadata())
        {
            self.draw_surface(&surface);
        }
    }

    /// Draws `surface`, which a call of the script's showed.
    fn draw_surface(&self, surface: &ScriptSurface) {
        let content = vec![surface.content()];
        let card = surface.card();
        let beside = |card| self.cards.draw_beside(surface.call(), card);
        // One that never waited has no card yet.
        beside(ServedCard::Started(card.clone()));
        beside(match surface.state {
            ScriptSurfaceState::Waiting => ServedCard::Updated { card, content },
            ScriptSurfaceState::Shown => ServedCard::Finished {
                presentation: card.into(),
                content,
            },
        });
    }

    fn draw(&self, card: ServedCard) {
        if self.drawn {
            self.cards.draw(card);
        }
    }

    /// Shows the plan, when a call, or a script's, changed the checklist
    /// since it last showed.
    fn show_plan(&self) {
        let mut plan = self
            .scope
            .plan
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Sent under the lock, so plans show in the order they were made.
        if let Some(entries) = plan.change() {
            self.cards.show_plan(entries);
        }
    }

    /// Draws the call ended with `result`, with what it shows besides the
    /// card, then what it links, as a Rho session's call does
    /// (`session_events/live.rs`). The tool ran under this call's id, so
    /// the work it started names the call by it.
    pub(super) fn finished(mut self, result: &ToolCompletion) {
        self.show_plan();
        for surface in self.script_surfaces.finished(self.id.as_str()) {
            self.draw_surface(&surface);
        }
        let (_ok, shown) = self.presenter.finished(&self.id, result);
        let mut content = finished_content(
            self.id.as_str(),
            result,
            &self.scope.cwd,
            self.reported.take(),
        );
        let linked = self
            .link
            .take()
            .and_then(|link| self.scope.links.content(link, self.id.as_str(), result));
        content.extend(linked);
        self.draw(ServedCard::Finished {
            presentation: shown.presentation,
            content,
        });
    }
}

#[cfg(test)]
#[path = "cards_tests.rs"]
mod tests;
