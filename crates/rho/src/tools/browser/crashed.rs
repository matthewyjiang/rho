//! What a call says when the process that showed a page or a frame died, for
//! lack of memory or by a crash. The tab stays, and works again once it loads a
//! page.

use super::calls::Reply;
use super::inputs::TabsRequest;
use super::tabs::{execution, Tabs};
use rho_browser::Crash;
use rho_sdk::tool::{ToolError, ToolErrorKind};

/// What a call needs of the page in its tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Need {
    Reads,
    Acts,
    /// Loads one, which gives a dead tab a new process.
    Loads,
    /// Works without one, as rho or the browser itself answers.
    Nothing,
}

/// The page a call is about.
pub(super) struct Subject {
    need: Need,
    /// The tab, or `None` when none is open yet, or it matters to none.
    tab: Option<String>,
}

impl Subject {
    /// What `request` is about, while `tabs` are as it finds them.
    pub(super) fn of(request: &TabsRequest, tabs: &Tabs) -> Self {
        let (need, named) = match request {
            TabsRequest::Navigate { tab_id, .. } => (Need::Loads, tab_id.as_deref()),
            TabsRequest::ReadPage { tab_id, .. }
            | TabsRequest::Find { tab_id, .. }
            | TabsRequest::GetPageText { tab_id }
            | TabsRequest::Screenshot { tab_id }
            | TabsRequest::Zoom { tab_id, .. }
            | TabsRequest::Scroll { tab_id, .. }
            | TabsRequest::ScrollTo { tab_id, .. } => (Need::Reads, tab_id.as_deref()),
            TabsRequest::Act { tab_id, .. } => (Need::Acts, tab_id.as_deref()),
            TabsRequest::ReadConsole { tab_id, .. } | TabsRequest::ReadNetwork { tab_id, .. } => {
                (Need::Nothing, tab_id.as_deref())
            }
            TabsRequest::SwitchTab { tab_id } => (Need::Nothing, Some(tab_id.as_str())),
            // The list marks each dead tab, and the others leave none behind.
            TabsRequest::NewTab | TabsRequest::ListTabs | TabsRequest::CloseTab { .. } => {
                return Self {
                    need: Need::Nothing,
                    tab: None,
                }
            }
        };
        Self {
            need,
            tab: named.or(tabs.current()).map(str::to_owned),
        }
    }

    /// Why the call cannot even start, if its page is dead already.
    pub(super) fn refused(&self, tabs: &Tabs) -> Option<ToolError> {
        match self.need {
            Need::Reads | Need::Acts => self.gone(tabs).map(execution),
            Need::Loads | Need::Nothing => None,
        }
    }

    /// `reply`, or what to say in its place, or with it, when the page is dead
    /// now that the call ended. Ask once the browser has answered something
    /// since, as the news that the page died may come after what that did to
    /// the call.
    pub(super) fn after(
        &self,
        reply: Result<Reply, ToolError>,
        tabs: &Tabs,
    ) -> Result<Reply, ToolError> {
        let Some(gone) = self.gone(tabs) else {
            return reply;
        };
        match (self.need, reply) {
            (Need::Reads, Ok(reply)) => Ok(reply),
            // A load can end well all the same, as a download does.
            (Need::Loads | Need::Nothing, Ok(reply)) => Ok(Reply {
                text: format!("{gone}\n\n{}", reply.text),
                ..reply
            }),
            (Need::Acts, Ok(reply)) => Err(execution(format!("{}\n\n{gone}", reply.text))),
            (_, Err(error)) if error.kind() != ToolErrorKind::Execution => Err(error),
            (Need::Reads, Err(_)) => Err(execution(gone)),
            // It says what the call had done by then.
            (Need::Acts | Need::Loads | Need::Nothing, Err(error)) => {
                Err(execution(format!("{}\n\n{gone}", error.message())))
            }
        }
    }

    fn gone(&self, tabs: &Tabs) -> Option<String> {
        let tab = match (&self.tab, self.need) {
            (Some(tab), _) => tab,
            // The call opened it.
            (None, Need::Loads) => tabs.current()?,
            (None, Need::Reads | Need::Acts | Need::Nothing) => return None,
        };
        let crash = tabs.crash(tab)?;
        Some(format!(
            "The page in {tab} is gone: {crash}. Reload it with navigate, or load another page there, to use the tab again."
        ))
    }
}

/// What to say of the frame a call was for, when its process died and the page
/// lives.
pub(super) fn frame_gone(crash: &Crash) -> String {
    format!(
        "That frame is gone: {crash}. The rest of the page still works; reload the page with navigate to bring the frame back."
    )
}

// Its fixture turns site isolation on by a shell script around the browser.
#[cfg(all(test, unix))]
#[path = "crashed_live_tests.rs"]
mod live_tests;
