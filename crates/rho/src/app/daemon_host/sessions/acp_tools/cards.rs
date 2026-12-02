//! The card a served call draws, the one a Rho session draws for its call
//! of the same tool, from the same presenter: started from the call's
//! arguments and the tool's start metadata, updated by its progress, and
//! finished by its result. What it shows besides its card is what a Rho
//! session's call shows (`session_events/call_content.rs`): its progress
//! and its result, a `ui` call's A2UI surface while it waits and once it
//! ends, and the browser tab a browser call acted on.

use std::path::PathBuf;

use rho_protocol::ToolContent;
use rho_sdk::{
    model::ToolCall,
    tool::{ToolMetadata, ToolProgress},
    ToolCallId, ToolCompletion,
};
use serde_json::Value;

use crate::{
    acp_runtime::agent_tools::CallCards,
    app::{
        interactive_presenter::InteractiveToolPresenter,
        session_events::call_content::{finished_content, progress_content, progress_surface},
    },
    cli_runtime::agent_event::ServedCard,
    tools::mcp::exported_name::McpToolNames,
};

/// One served call's card, from its start to its end.
pub(super) struct CallCard {
    /// Draws this call alone, as a Rho session's presenter draws each of
    /// its calls.
    presenter: InteractiveToolPresenter,
    id: ToolCallId,
    cards: CallCards,
    /// The session's working directory, which the result's file paths are
    /// under.
    cwd: PathBuf,
    /// The last surface the call's progress showed, which its end shows
    /// again unless its output names one.
    reported: Option<ToolContent>,
}

impl CallCard {
    /// Draws call `id` of tool `name` starting, with `arguments` and the
    /// tool's start `metadata`, titled as in a session working in `cwd`.
    pub(super) fn start(
        cards: CallCards,
        cwd: PathBuf,
        id: ToolCallId,
        name: &str,
        arguments: &Value,
        metadata: ToolMetadata,
    ) -> Self {
        // rho's own tools, none of an MCP server's.
        let mut presenter = InteractiveToolPresenter::new(cwd.clone(), McpToolNames::default());
        presenter.proposed(ToolCall::new(
            id.to_string(),
            name.to_owned(),
            arguments.clone(),
        ));
        let card = presenter
            .started(id.clone(), name.to_owned(), metadata)
            .card;
        cards.draw(ServedCard::Started(card));
        Self {
            presenter,
            id,
            cards,
            cwd,
            reported: None,
        }
    }

    /// Draws the call's `progress`, with what it shows besides the card.
    pub(super) fn progress(&mut self, progress: &ToolProgress) {
        let card = self.presenter.updated(&self.id, progress).card;
        let surface = progress_surface(progress);
        if surface.is_some() {
            self.reported.clone_from(&surface);
        }
        let content = progress_content(progress, surface);
        self.cards.draw(ServedCard::Updated { card, content });
    }

    /// Draws the call ended with `result`, with what it shows besides the
    /// card.
    pub(super) fn finished(mut self, result: &ToolCompletion) {
        let (_ok, shown) = self.presenter.finished(&self.id, result);
        let content = finished_content(result, &self.cwd, self.reported.take());
        self.cards.draw(ServedCard::Finished {
            presentation: shown.presentation,
            content,
        });
    }
}
