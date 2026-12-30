//! The browser tools: `navigate` and the tools that read pages, act on
//! them and manage tabs, named and shaped after Anthropic's browser toolset.
//!
//! They drive the daemon's shared headless browser through the session's
//! [`SessionBrowser`], in a browser context of the session's own. Only a
//! daemon session gets one, so only it gets these tools. Its tabs
//! ([`session_tabs`]) exist whether or not its agent has the tools, so a
//! person can drive them from a client either way. The model calls them
//! through `codemode`, and the system prompt names them: a session that
//! never browses pays for one line, not twenty-four schemas.

mod actions;
mod calls;
mod captured;
mod crashed;
mod cursor;
mod documents;
mod downloads;
mod inputs;
mod keys;
mod loading;
mod opt_in;
mod person;
mod reads;
mod recipient;
mod redact;
mod refs;
mod schema;
mod snapshot;
mod tabs;
mod text;
mod typing;
mod view;

use super::sdk_registry::{StaticToolBundle, ToolBundle};
use crate::browser::config::BrowserConfig;
use crate::browser::drive::PersonTabs;
use crate::browser::SessionBrowser;
use futures_util::future::BoxFuture;
use rho_sdk::tool::Tool;
use schema::Action;
use std::sync::Arc;
use tabs::SessionTabs;

/// The names of the browser tools.
pub(crate) fn tool_names() -> impl Iterator<Item = &'static str> {
    Action::ALL.into_iter().map(Action::name)
}

/// The session's tabs, kept for as long as the session's tool set: a person
/// drives them from a client whether or not the agent has the browser
/// tools, and the agent's tools, when it has them, act on the same tabs.
/// The bundle offers no tool; its shutdown takes the tabs from a person who
/// drives them and closes the session's browser context.
pub(super) fn session_tabs(browser: SessionBrowser) -> TabsBundle {
    let tabs = Arc::new(SessionTabs::new(browser.clone()));
    let person: Arc<dyn PersonTabs> = tabs.clone();
    browser.drive_with(Arc::downgrade(&person));
    TabsBundle { tabs }
}

/// The session's tabs, from [`session_tabs`].
pub(super) struct TabsBundle {
    tabs: Arc<SessionTabs>,
}

impl TabsBundle {
    /// The agent's browser tools that `[browser]` as `config` offers, on
    /// these tabs, reached through `codemode`: a session rarely browses, and
    /// the tools' schemas would cost every request.
    pub(super) fn agent_bundle(
        &self,
        max_output_bytes: usize,
        config: &BrowserConfig,
    ) -> StaticToolBundle {
        let offer = Arc::new(calls::Offer::new(config));
        let tools = offer
            .actions
            .iter()
            .map(|&action| {
                Arc::new(calls::BrowserTool {
                    tabs: Arc::clone(&self.tabs),
                    action,
                    max_output_bytes,
                    offer: Arc::clone(&offer),
                }) as Arc<dyn Tool>
            })
            .collect();
        StaticToolBundle::script_only(tools, Action::summary(&offer.actions))
    }
}

impl ToolBundle for TabsBundle {
    fn tools(&self) -> &[Arc<dyn Tool>] {
        &[]
    }

    fn shutdown(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {
            let person: Arc<dyn PersonTabs> = self.tabs.clone();
            self.tabs.browser().stop_driving(&Arc::downgrade(&person));
            self.tabs.release().await;
        })
    }
}
