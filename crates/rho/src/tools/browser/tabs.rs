//! A session's tabs: the browser context they live in, which one is
//! current, and each one's refs.
//!
//! The session's browser tools share one [`SessionTabs`]. Each call holds
//! the session's context for as long as it runs, so the browser does not
//! close under it, and lets go when it returns, so an idle session leaves
//! the browser free to close.

use super::refs::{Refs, StaleRef};
use super::schema::NAVIGATION_LIMIT;
use super::text::TabLine;
use crate::browser::SessionBrowser;
use rho_browser::cdp::dom::{ResolveNode, ScrollIntoViewIfNeeded};
use rho_browser::cdp::page::GetFrameTree;
use rho_browser::cdp::runtime::{
    CallArgument, CallFunctionOn, Evaluate, ExecutionContextId, ReleaseObject,
};
use rho_browser::cdp::{page::CreateIsolatedWorld, Command};
use rho_browser::cdp::{BackendNodeId, BrowserContextId};
use rho_browser::manager::Context;
use rho_browser::tab::{Dialogs, LoadError, Step, Tab, Viewport, Watch};
use rho_browser::CdpError;
use rho_sdk::tool::{ToolError, ToolErrorKind};
use serde_json::Value;
use std::time::Duration;

/// Every tab's size: 1280 by 800 CSS pixels, a common laptop viewport. A
/// screenshot of it costs ⌈1280/28⌉ × ⌈800/28⌉ = 1,334 image tokens, and
/// fits the 1,568-pixel edge Claude takes without downscaling.
pub(super) const VIEWPORT: Viewport = Viewport {
    width: 1280,
    height: 800,
};

/// How many tabs a session may have open, a tripwire rather than a target.
/// Each heavy real page measured 23 to 153 MB of PSS in chrome-headless-shell
/// on Linux, so ten bound the worst case near 1.5 GB.
pub(super) const TAB_LIMIT: usize = 10;

/// How long one call to the browser may go unanswered before the tool gives
/// up on it. The slowest call the tools make, reading Wikipedia's 24,324-node
/// accessibility tree, took 481 ms (chrome-headless-shell 158, Linux).
const CALL_LIMIT: Duration = Duration::from_secs(10);

/// The tabs of one session's browser context.
pub(super) struct SessionTabs {
    browser: SessionBrowser,
    tabs: tokio::sync::Mutex<Tabs>,
}

#[derive(Default)]
pub(super) struct Tabs {
    /// The browser context the tabs live in. A call that gets another one
    /// finds the tabs gone with the old one.
    context: Option<BrowserContextId>,
    open: Vec<OpenTab>,
    current: Option<String>,
    opened: usize,
    /// The tab list the model was last shown, so a call shows it again only
    /// when it changed.
    shown: Vec<TabLine>,
}

pub(super) struct OpenTab {
    pub(super) id: String,
    tab: Tab,
    pub(super) refs: Refs,
    /// The isolated world rho's own scripts run in, and the document it
    /// belongs to.
    world: Option<(String, ExecutionContextId)>,
}

/// A call's hold on the session's context and tabs.
pub(super) struct Held<'a> {
    pub(super) context: Context,
    pub(super) tabs: tokio::sync::MutexGuard<'a, Tabs>,
    /// Set when the browser closed since the session's last call, taking
    /// its tabs.
    pub(super) lost_tabs: bool,
}

impl SessionTabs {
    pub(super) fn new(browser: SessionBrowser) -> Self {
        Self {
            browser,
            tabs: tokio::sync::Mutex::default(),
        }
    }

    /// The session's context and tabs, starting the browser if it is not
    /// running.
    pub(super) async fn hold(&self) -> Result<Held<'_>, ToolError> {
        // Locked first, so calls get their contexts in the order they hold
        // the tabs, and an older context never replaces a newer one.
        let mut tabs = self.tabs.lock().await;
        let context = self.browser.context().await.map_err(execution)?;
        // A new context has none of the tabs the session had, which went
        // with the browser that closed, or with the context the session
        // released.
        let lost_tabs = tabs.follow(context.id());
        Ok(Held {
            context,
            tabs,
            lost_tabs,
        })
    }

    /// Closes the session's context and its tabs.
    pub(super) async fn release(&self) {
        self.tabs.lock().await.forget();
        self.browser.release().await;
    }
}

impl Tabs {
    /// Moves to `context`, forgetting the tabs of any other, and returns
    /// whether there were any.
    fn follow(&mut self, context: &BrowserContextId) -> bool {
        if self.context.as_ref() == Some(context) {
            return false;
        }
        let had_tabs = self.forget();
        self.context = Some(context.clone());
        had_tabs
    }

    /// Forgets every tab, returning whether there were any. Numbering goes
    /// on while the session stays loaded, so a new tab does not take the id
    /// of one the model saw in this load of the session.
    fn forget(&mut self) -> bool {
        let had_tabs = !self.open.is_empty();
        *self = Self {
            opened: self.opened,
            ..Self::default()
        };
        had_tabs
    }

    /// The tab `id` names, or the current one.
    pub(super) fn get(&mut self, id: Option<&str>) -> Result<&mut OpenTab, ToolError> {
        let id = match id.or(self.current.as_deref()) {
            Some(id) => id.to_owned(),
            None => return Err(execution("No tab is open. Open a page with navigate.")),
        };
        let open = self.ids();
        self.open
            .iter_mut()
            .find(|tab| tab.id == id)
            .ok_or_else(|| {
                ToolError::new(
                    ToolErrorKind::InvalidArguments,
                    format!("There is no tab {id}. Open tabs: {open}."),
                )
            })
    }

    /// Opens a tab in `context` and makes it current.
    pub(super) async fn open(&mut self, context: &Context) -> Result<&mut OpenTab, ToolError> {
        if self.open.len() >= TAB_LIMIT {
            return Err(execution(format!(
                "This session has {TAB_LIMIT} tabs open, the most it may; close one with close_tab first."
            )));
        }
        let tab = answer(Tab::open(context.connection(), context.id(), VIEWPORT))
            .await
            .map_err(|error| execution(format!("could not open a tab: {error}")))?;
        self.opened += 1;
        let id = format!("tab-{}", self.opened);
        self.current = Some(id.clone());
        self.open.push(OpenTab {
            id,
            tab,
            refs: Refs::default(),
            world: None,
        });
        Ok(self.open.last_mut().expect("just pushed"))
    }

    /// Makes tab `id` current.
    pub(super) fn switch(&mut self, id: &str) -> Result<(), ToolError> {
        self.get(Some(id))?;
        self.current = Some(id.to_owned());
        Ok(())
    }

    /// Closes tab `id`. The last tab opened becomes current if it was.
    pub(super) async fn close(&mut self, id: &str) -> Result<(), ToolError> {
        self.get(Some(id))?;
        let index = self
            .open
            .iter()
            .position(|tab| tab.id == id)
            .expect("found above");
        let closed = self.open.remove(index);
        if self.current.as_deref() == Some(id) {
            self.current = self.open.last().map(|tab| tab.id.clone());
        }
        // A tab the browser already closed is closed all the same.
        let _ = answer(closed.tab.close()).await;
        Ok(())
    }

    pub(super) fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    /// The open tabs with their titles and URLs now.
    pub(super) async fn lines(&self) -> Vec<TabLine> {
        let mut lines = Vec::with_capacity(self.open.len());
        for open in &self.open {
            let (title, url) = match answer(open.tab.info()).await {
                Ok(info) => (info.title, info.url),
                Err(_) => (String::new(), String::new()),
            };
            lines.push(TabLine {
                id: open.id.clone(),
                title,
                url,
            });
        }
        lines
    }

    /// Records `lines` as the tab list the model has seen, returning
    /// whether it differs from the one before.
    pub(super) fn note_shown(&mut self, lines: &[TabLine]) -> bool {
        let changed = self.shown != lines;
        if changed {
            self.shown = lines.to_vec();
        }
        changed
    }

    fn ids(&self) -> String {
        let ids: Vec<&str> = self.open.iter().map(|tab| tab.id.as_str()).collect();
        if ids.is_empty() {
            "none".to_owned()
        } else {
            ids.join(", ")
        }
    }
}

impl OpenTab {
    /// `tab`, as the tool code sees an open tab, for tests that drive a real
    /// browser.
    #[cfg(test)]
    pub(super) fn of(tab: Tab) -> Self {
        Self {
            id: "tab-1".to_owned(),
            tab,
            refs: Refs::default(),
            world: None,
        }
    }

    #[cfg(test)]
    pub(super) fn tab(&self) -> &Tab {
        &self.tab
    }

    /// The loader of the tab's current document, after which its refs
    /// follow.
    pub(super) async fn document(&mut self) -> Result<String, ToolError> {
        let loader = self
            .call(&GetFrameTree {})
            .await?
            .frame_tree
            .frame
            .loader_id;
        self.refs.follow(&loader);
        Ok(loader)
    }

    /// The node `element`, a ref such as `ref_3`, names in the tab's
    /// current document.
    pub(super) async fn node(&mut self, element: &str) -> Result<BackendNodeId, ToolError> {
        let loader = self.document().await?;
        self.refs
            .node(element, &loader)
            .map_err(|error| execution(error.to_string()))
    }

    /// Starts watching for a navigation an input sets off.
    pub(super) fn watch(&self) -> Watch {
        self.tab.watch()
    }

    /// Loads `url`; [`NAVIGATION_LIMIT`] bounds it.
    pub(super) async fn load(&self, url: &str) -> Result<(), LoadError> {
        self.tab.load(url, NAVIGATION_LIMIT).await
    }

    /// Takes `step` through the tab's history; [`NAVIGATION_LIMIT`] bounds it.
    pub(super) async fn go(&self, step: Step) -> Result<(), LoadError> {
        self.tab.go(step, NAVIGATION_LIMIT).await
    }

    /// The tab's URL, or empty if the browser did not say.
    pub(super) async fn url(&self) -> String {
        answer(self.tab.info())
            .await
            .map(|info| info.url)
            .unwrap_or_default()
    }

    /// The dialogs the page opened, and the tab dismissed, since the last
    /// call.
    pub(super) fn take_dialogs(&self) -> Dialogs {
        self.tab.take_dialogs()
    }

    /// Scrolls `node`, which `element` names, into view.
    pub(super) async fn scroll_into_view(
        &self,
        node: BackendNodeId,
        element: &str,
    ) -> Result<(), ToolError> {
        let scrolled = within_limit(self.tab.page().call(&ScrollIntoViewIfNeeded {
            backend_node_id: node,
        }))
        .await;
        match scrolled {
            Ok(_) => Ok(()),
            // The browser no longer has the node, such as after the page
            // removed it.
            Err(CallError::Browser(CdpError::Protocol { .. })) => {
                Err(execution(StaleRef(element.to_owned()).to_string()))
            }
            Err(error) => Err(execution(format!("the browser could not do that: {error}"))),
        }
    }

    /// Sends `command` to the tab, failing when it goes unanswered for
    /// [`CALL_LIMIT`].
    pub(super) async fn call<C: Command>(&self, command: &C) -> Result<C::Response, ToolError> {
        answer(self.tab.page().call(command))
            .await
            .map_err(|error| execution(format!("the browser could not do that: {error}")))
    }

    /// rho's isolated world of the tab's document, where the page's own
    /// scripts cannot change what rho's scripts see.
    async fn world(&mut self) -> Result<ExecutionContextId, ToolError> {
        let loader = self.document().await?;
        if let Some((world_loader, world)) = &self.world {
            if *world_loader == loader {
                return Ok(*world);
            }
        }
        let world = self
            .call(&CreateIsolatedWorld {
                frame_id: self.tab.frame().clone(),
                world_name: "rho".to_owned(),
            })
            .await?
            .execution_context_id;
        self.world = Some((loader, world));
        Ok(world)
    }

    /// Runs `expression` in rho's isolated world and returns its value.
    pub(super) async fn evaluate(&mut self, expression: &str) -> Result<Value, ToolError> {
        let world = self.world().await?;
        let evaluated = self
            .call(&Evaluate {
                expression: expression.to_owned(),
                context_id: Some(world),
                return_by_value: true,
                await_promise: true,
            })
            .await?;
        if let Some(exception) = evaluated.exception_details {
            return Err(execution(format!(
                "the browser could not read the page: {}",
                exception.text
            )));
        }
        Ok(evaluated.result.value.unwrap_or(Value::Null))
    }

    /// Calls `function` in rho's isolated world with `node`, which
    /// `element` names, as `this`, and returns its value.
    pub(super) async fn call_on(
        &mut self,
        node: BackendNodeId,
        element: &str,
        function: &str,
        arguments: Vec<Value>,
    ) -> Result<Value, ToolError> {
        let world = self.world().await?;
        let resolved = within_limit(self.tab.page().call(&ResolveNode {
            backend_node_id: node,
            execution_context_id: world,
        }))
        .await;
        let object = match resolved {
            Ok(resolved) => resolved.object.object_id,
            // The browser no longer has the node.
            Err(CallError::Browser(CdpError::Protocol { .. })) => None,
            Err(error) => return Err(execution(format!("the browser could not do that: {error}"))),
        }
        .ok_or_else(|| execution(StaleRef(element.to_owned()).to_string()))?;
        let called = self
            .call(&CallFunctionOn {
                function_declaration: function.to_owned(),
                object_id: object.clone(),
                arguments: arguments
                    .into_iter()
                    .map(|value| CallArgument { value })
                    .collect(),
                return_by_value: true,
                await_promise: false,
            })
            .await;
        // Best effort: the handle goes with the document anyway.
        let _ = answer(self.tab.page().call(&ReleaseObject { object_id: object })).await;
        let called = called?;
        if let Some(exception) = called.exception_details {
            return Err(execution(format!(
                "the browser could not do that: {}",
                exception.text
            )));
        }
        Ok(called.result.value.unwrap_or(Value::Null))
    }
}

/// `call`, or a timeout error when the browser does not answer within
/// [`CALL_LIMIT`].
async fn answer<T>(
    call: impl std::future::Future<Output = Result<T, CdpError>>,
) -> Result<T, String> {
    within_limit(call).await.map_err(|error| error.to_string())
}

/// Why a call to the browser failed.
#[derive(Debug, thiserror::Error)]
enum CallError {
    #[error(transparent)]
    Browser(CdpError),
    #[error("the browser did not answer within {} s", CALL_LIMIT.as_secs())]
    Unanswered,
}

/// `call`, failing when the browser does not answer within [`CALL_LIMIT`].
async fn within_limit<T>(
    call: impl std::future::Future<Output = Result<T, CdpError>>,
) -> Result<T, CallError> {
    match tokio::time::timeout(CALL_LIMIT, call).await {
        Ok(result) => result.map_err(CallError::Browser),
        Err(_) => Err(CallError::Unanswered),
    }
}

pub(super) fn execution(message: impl Into<String>) -> ToolError {
    ToolError::new(ToolErrorKind::Execution, message)
}
