//! Each browser tool as an SDK tool: its input parsed before the browser
//! starts, then one function per tool on the session's tabs.

use super::actions::{self, Done};
use super::crashed::Subject;
use super::downloads::Started;
use super::inputs::{Request, TabsRequest};
use super::recipient::Asks;
use super::schema::Action;
use super::tabs::{execution, show_loading, Held, SessionTabs, Tabs};
use super::text::{self, Destination, READ_LIMIT};
use super::{captured, loading, reads, view};
use crate::browser::config::BrowserConfig;
use crate::browser::navigation;
use crate::browser::view::{acted_on, Placed};
use rho_browser::manager::Context;
use rho_browser::tab::{LoadError, Step, Unfinished};
use rho_sdk::model::{ImageContent, ToolSpec};
use rho_sdk::tool::{
    OperationKind, Tool, ToolAsset, ToolContext, ToolError, ToolFuture, ToolInvocation,
    ToolMetadata, ToolOutput, ToolSecurity,
};
use rho_sdk::{CapabilityKind, CapabilityRequest, CapabilitySource, NetworkTarget};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub(super) struct BrowserTool {
    pub(super) tabs: Arc<SessionTabs>,
    pub(super) action: Action,
    pub(super) max_output_bytes: usize,
    pub(super) offer: Arc<Offer>,
}

/// What `[browser]` offers a session: which tools, and where
/// `file_upload` takes files from.
#[derive(Debug)]
pub(super) struct Offer {
    pub(super) actions: Vec<Action>,
    pub(super) upload_dir: Option<PathBuf>,
}

impl Offer {
    pub(super) fn new(config: &BrowserConfig) -> Self {
        Self {
            actions: Action::offered(config),
            upload_dir: config.upload_dir.clone(),
        }
    }
}

impl Default for Offer {
    fn default() -> Self {
        Self::new(&BrowserConfig::default())
    }
}

impl Tool for BrowserTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: self.action.name().into(),
            description: self.action.description(),
            input_schema: self.action.input_schema(),
        }
    }

    fn security(&self) -> ToolSecurity {
        match self.action {
            Action::Wait => ToolSecurity::built_in([]),
            _ => ToolSecurity::built_in([CapabilityKind::Network]),
        }
    }

    fn start_metadata(&self, _arguments: &Value) -> ToolMetadata {
        match self.action {
            Action::Wait => ToolMetadata::new(),
            _ => ToolMetadata::new().operation(OperationKind::Network),
        }
    }

    fn call<'a>(&'a self, invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let arguments = invocation.into_arguments();
            let upload_dir = self.offer.upload_dir.as_deref();
            let request = match Request::parse(self.action, arguments, upload_dir)? {
                Request::Wait { seconds } => {
                    let downloads = Started::watch(self.tabs.browser().downloads());
                    let waited = wait(seconds, &context).await?;
                    return with_downloads(Ok(waited), downloads.told().await)
                        .map(Reply::into_output);
                }
                Request::Tabs(request) => request,
            };
            // Checked before the browser starts, so a refusal costs
            // nothing. The browser checks every later load itself.
            if let TabsRequest::Navigate {
                destination: Destination::Url(url),
                ..
            } = &request
            {
                navigation::allowed(url.as_str())
                    .await
                    .map_err(|reason| execution(format!("Navigation refused: {reason}.")))?;
                let target = NetworkTarget::Url(url.to_string());
                authorize(&context, target, Action::Navigate).await?;
            }
            let card_tab = request.card_tab();
            let mut held = self.tabs.hold().await?;
            let before = held.tabs.current().map(str::to_owned);
            let downloads = Started::watch(self.tabs.browser().downloads());
            let subject = Subject::of(&request, &held.tabs);
            let reply = match subject.refused(&held.tabs) {
                Some(refused) => Err(refused),
                None => {
                    let reply = self.run(&mut held, request, &downloads, &context).await;
                    // Asks the browser about each tab, so its word of a page that
                    // died meanwhile is here after it.
                    held.show_tabs().await;
                    subject.after(reply, &held.tabs)
                }
            };
            let placed = reply.as_ref().ok().and_then(|reply| reply.placed.clone());
            let tabs = &held.tabs;
            let card_tab = card_tab.linked(before.as_deref(), tabs.current(), |id| tabs.has(id));
            // Last to wait, so a call that is dropped before takes no report
            // with it.
            let reply = with_downloads(reply, downloads.told().await);
            after_notices(reply, held.person_drove, held.lost_tabs).map(|output| match card_tab {
                Some(tab) => {
                    let metadata = acted_on(output.presentation().clone(), &tab, placed.as_ref());
                    output.metadata(metadata)
                }
                None => output,
            })
        })
    }
}

impl BrowserTool {
    async fn run(
        &self,
        held: &mut Held<'_>,
        request: TabsRequest,
        downloads: &Started<'_>,
        context: &ToolContext,
    ) -> Result<Reply, ToolError> {
        let tabs = &mut held.tabs;
        let limit = READ_LIMIT.min(self.max_output_bytes);
        match request {
            TabsRequest::Navigate {
                destination,
                tab_id,
            } => navigate(held, &destination, tab_id.as_deref(), downloads).await,
            TabsRequest::ReadPage {
                filter,
                depth,
                element,
                tab_id,
            } => {
                let open = tabs.get(tab_id.as_deref())?;
                reads::read_page(open, filter, depth, element.as_deref(), limit).await
            }
            TabsRequest::Find { query, tab_id } => {
                let open = tabs.get(tab_id.as_deref())?;
                reads::find(open, &query, limit).await
            }
            TabsRequest::GetPageText { tab_id } => {
                let open = tabs.get(tab_id.as_deref())?;
                reads::page_text(open, limit).await
            }
            TabsRequest::Screenshot { tab_id } => {
                view::screenshot(tabs.get(tab_id.as_deref())?).await
            }
            TabsRequest::Zoom { region, tab_id } => {
                view::zoom(tabs.get(tab_id.as_deref())?, region).await
            }
            TabsRequest::Scroll {
                x,
                y,
                direction,
                notches,
                tab_id,
            } => view::scroll(tabs.get(tab_id.as_deref())?, x, y, direction, notches).await,
            TabsRequest::ScrollTo { element, tab_id } => {
                view::scroll_to(tabs.get(tab_id.as_deref())?, &element).await
            }
            TabsRequest::ReadConsole { filter, tab_id } => {
                let capture = tabs.capture_of(tab_id.as_deref()).await?;
                let open = tabs.get(tab_id.as_deref())?;
                captured::console(open, &capture, &filter, limit).await
            }
            TabsRequest::ReadNetwork { query, tab_id } => {
                let capture = tabs.capture_of(tab_id.as_deref()).await?;
                let open = tabs.get(tab_id.as_deref())?;
                captured::network(open, &capture, &query, limit).await
            }
            TabsRequest::Act { act, tab_id } => {
                let open = tabs.get(tab_id.as_deref())?;
                // Asked of each action, so a mode that only reads, such as
                // plan mode, can refuse it.
                let asks = Asks::about(open.url().await, context, self.action).await?;
                let done = actions::run(open, &act, &asks).await;
                if done.as_ref().is_ok_and(|done| done.may_download) {
                    downloads.possible().await;
                }
                acted(tabs, &held.context, tab_id.as_deref(), done).await
            }
            TabsRequest::NewTab => {
                let id = tabs.open(&held.context).await?.id.clone();
                let lines = tabs.lines().await;
                tabs.note_shown(&lines);
                Ok(Reply::text(format!(
                    "Created new tab with tab_id: {id}, URL: about:blank. It is now the current tab."
                )))
            }
            TabsRequest::ListTabs => {
                let opened = text::page_tabs(&tabs.take_in(&held.context).await);
                let lines = tabs.lines().await;
                tabs.note_shown(&lines);
                let list = text::tab_list(&lines, tabs.current());
                Ok(Reply::text(match opened {
                    Some(opened) => format!("{opened}\n\n{list}"),
                    None => list,
                }))
            }
            TabsRequest::SwitchTab { tab_id } => {
                tabs.switch(&tab_id)?;
                Ok(Reply::text(format!("Switched to tab {tab_id}")))
            }
            TabsRequest::CloseTab { tab_id } => {
                tabs.close(&tab_id, held.browser.downloads()).await?;
                let mut text = format!("Closed tab {tab_id}");
                if let Some(current) = tabs.current().map(str::to_owned) {
                    with_tab_context(tabs, &held.context, &current, &mut text).await;
                }
                Ok(Reply::text(text))
            }
        }
    }
}

/// What a browser tool answers.
pub(super) struct Reply {
    pub(super) text: String,
    pub(super) image: Option<Image>,
    /// Where the element a click or hover by ref acted on was.
    pub(super) placed: Option<Placed>,
}

/// A captured image, base64 for the model and decoded for the transcript.
pub(super) struct Image {
    pub(super) data: String,
    pub(super) bytes: Vec<u8>,
}

impl Reply {
    pub(super) fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            image: None,
            placed: None,
        }
    }

    fn into_output(self) -> ToolOutput {
        let output = ToolOutput::text(self.text);
        match self.image {
            None => output,
            Some(Image { data, bytes }) => output
                .metadata(ToolMetadata::new().asset(ToolAsset::new("image/jpeg", bytes)))
                .with_images(vec![ImageContent {
                    data,
                    mime_type: "image/jpeg".to_owned(),
                }]),
        }
    }
}

/// `reply` as the tool's output, telling the model first what happened to
/// the session's browser while it was not looking: since its last call, a
/// person drove it, or the browser closed, taking the session's earlier
/// tabs.
fn after_notices(
    reply: Result<Reply, ToolError>,
    person_drove: bool,
    lost_tabs: bool,
) -> Result<ToolOutput, ToolError> {
    const PERSON_DROVE: &str = "A person drove the browser since this session's last browser call, so its pages may have changed: refs from earlier reads may be stale.";
    const LOST_TABS: &str = "The browser closed since this session's last browser call (it closes after going unused for a while, and when it crashes), so the session's earlier tabs and refs are gone.";
    let notices: Vec<&str> = [
        person_drove.then_some(PERSON_DROVE),
        lost_tabs.then_some(LOST_TABS),
    ]
    .into_iter()
    .flatten()
    .collect();
    if notices.is_empty() {
        return reply.map(Reply::into_output);
    }
    let notices = notices.join("\n\n");
    match reply {
        Ok(mut reply) => {
            reply.text = format!("{notices}\n\n{}", reply.text);
            Ok(reply.into_output())
        }
        Err(error) => Err(ToolError::new(
            error.kind(),
            format!("{notices}\n\n{}", error.message()),
        )),
    }
}

/// `reply` followed by what became of the session's downloads, if anything
/// did since the last call.
fn with_downloads(
    reply: Result<Reply, ToolError>,
    downloads: Option<String>,
) -> Result<Reply, ToolError> {
    let Some(downloads) = downloads else {
        return reply;
    };
    match reply {
        Ok(reply) => Ok(Reply {
            text: format!("{}\n\n{downloads}", reply.text),
            ..reply
        }),
        Err(error) => Err(ToolError::new(
            error.kind(),
            format!("{}\n\n{downloads}", error.message()),
        )),
    }
}

async fn navigate(
    held: &mut Held<'_>,
    destination: &Destination,
    tab_id: Option<&str>,
    downloads: &Started<'_>,
) -> Result<Reply, ToolError> {
    let browser = held.browser;
    let tabs = &mut held.tabs;
    let open = match (tab_id, tabs.current()) {
        (None, None) => tabs.open(&held.context).await?,
        (tab_id, _) => tabs.get(tab_id)?,
    };
    let new_url = match destination {
        Destination::Url(url) => Some(url.as_str()),
        Destination::Back | Destination::Forward | Destination::Reload => None,
    };
    let loading = show_loading(browser, held.context.id(), open, new_url);
    let (loaded, target) = match destination {
        Destination::Url(url) => (open.load(url.as_str()).await, url.to_string()),
        Destination::Back => (open.go(Step::Back).await, "the previous page".to_owned()),
        Destination::Forward => (open.go(Step::Forward).await, "the next page".to_owned()),
        Destination::Reload => (open.go(Step::Reload).await, "the reloaded page".to_owned()),
    };
    drop(loading);
    let dialogs = text::dialogs(&open.take_dialogs());
    if let Err(LoadError::Download) = loaded {
        downloads.expected().await;
        let id = open.id.clone();
        let result = match open.tab().page().crash() {
            None => format!("tab {id} stays on the page it showed"),
            Some(_) => format!("tab {id} still shows none"),
        };
        let mut text = format!(
            "{} is a download, not a page, so {result}.",
            text::url(&target)
        );
        with_tab_context(tabs, &held.context, &id, &mut text).await;
        return Ok(Reply::text(text));
    }
    let unfinished = open.tab().take_unfinished();
    if let Err(error) = loaded {
        let shown = match error {
            // It was dead before, and no page came since.
            LoadError::TimedOut(_) if open.tab().page().crash().is_some() => None,
            LoadError::TimedOut(_) => Some(open.url().await),
            _ => None,
        };
        let mut message = navigation_failed(&target, error, unfinished, shown.as_deref()).await;
        if let Some(dialogs) = dialogs {
            message.push_str("\n\n");
            message.push_str(&dialogs);
        }
        return Err(execution(message));
    }
    let id = open.id.clone();
    let url = match open.url().await {
        url if url.is_empty() => target,
        url => url,
    };
    let mut text = format!("Navigated to {}", text::url(&url));
    if let Some(unfinished) = unfinished {
        let left_open = loading::left_open("The page", &unfinished).await;
        text.push_str(&format!(". {left_open}"));
    }
    if let Some(dialogs) = dialogs {
        text.push_str("\n\n");
        text.push_str(&dialogs);
    }
    with_tab_context(tabs, &held.context, &id, &mut text).await;
    Ok(Reply::text(text))
}

/// `done`, what an action did on tab `tab_id` or why it failed, followed
/// by the dialogs the page opened meanwhile and, when it did, the tab list
/// if it changed, such as when the action navigated.
async fn acted(
    tabs: &mut Tabs,
    context: &Context,
    tab_id: Option<&str>,
    done: Result<Done, ToolError>,
) -> Result<Reply, ToolError> {
    // A tab that closed has no dialogs left to tell of.
    let Ok(open) = tabs.get(tab_id) else {
        return done.map(|done| Reply::text(done.text));
    };
    let id = open.id.clone();
    let dialogs = text::dialogs(&open.take_dialogs());
    let (mut text, placed) = match (done, dialogs) {
        (Ok(done), None) => (done.text, done.placed),
        (Ok(done), Some(dialogs)) => (format!("{}\n\n{dialogs}", done.text), done.placed),
        (Err(error), None) => return Err(error),
        (Err(error), Some(dialogs)) => {
            let message = format!("{}\n\n{dialogs}", error.message());
            return Err(ToolError::new(error.kind(), message));
        }
    };
    with_tab_context(tabs, context, &id, &mut text).await;
    Ok(Reply {
        placed,
        ..Reply::text(text)
    })
}

/// Appends to `text` the tabs pages in `context` opened since the last
/// look, and the tab list, as seen from tab `id`, when the model has not
/// seen it as it is now.
async fn with_tab_context(tabs: &mut Tabs, context: &Context, id: &str, text: &mut String) {
    if let Some(opened) = text::page_tabs(&tabs.take_in(context).await) {
        text.push_str("\n\n");
        text.push_str(&opened);
    }
    let lines = tabs.lines().await;
    if tabs.note_shown(&lines) {
        text.push_str("\n\n");
        text.push_str(&text::tab_context(&lines, id));
    }
}

/// Why navigating to `target` failed, what the page `unfinished` waited for,
/// and which page the tab shows after a timeout, if any: empty when the browser
/// did not say.
async fn navigation_failed(
    target: &str,
    error: LoadError,
    unfinished: Option<Unfinished>,
    shown: Option<&str>,
) -> String {
    match error {
        LoadError::TimedOut(limit) => {
            let shown = match shown {
                None => String::new(),
                Some(shown) => {
                    let which = match shown {
                        "" => String::new(),
                        shown if shown == target => String::new(),
                        shown => format!(" The tab shows {}.", text::url(shown)),
                    };
                    format!("{which} Use screenshot or read_page to see what loaded.")
                }
            };
            format!(
                "Navigation to {target} timed out after {} s, and its loading was stopped.{shown}{}",
                limit.as_secs(),
                loading::was_missing(unfinished)
            )
        }
        LoadError::NextFailed { from, to, reason } => {
            loading::next_failed(&from, &to, reason.as_deref()).await
        }
        LoadError::Failed(reason) if reason == loading::REFUSED => {
            format!(
                "Navigation to {target} was refused: {}.",
                loading::WHY_REFUSED
            )
        }
        // rho's proxy did not make a connection the page needed.
        LoadError::Failed(reason) if reason == loading::UNCONNECTED => {
            match loading::unconnected(target).await {
                Some(why) => format!("Navigation to {target} failed: {why}."),
                None => format!("Navigation to {target} failed: the browser could not connect."),
            }
        }
        LoadError::Failed(reason) => format!("Navigation to {target} failed: {reason}."),
        LoadError::NoHistory(_)
        | LoadError::Closed
        | LoadError::Crashed
        | LoadError::Download
        | LoadError::Cdp(_) => {
            format!("Navigation to {target} failed: {error}.")
        }
    }
}

async fn wait(seconds: f64, context: &ToolContext) -> Result<Reply, ToolError> {
    tokio::select! {
        () = tokio::time::sleep(Duration::from_secs_f64(seconds)) => {}
        () = context.cancellation().cancelled() => return Err(ToolError::cancelled()),
    }
    Ok(Reply::text(format!("Waited {seconds} s.")))
}

/// Asks the session's permission policy whether `action` may reach
/// `target`: load a URL, as `fetch_content` does for one it fetches, or act
/// on the page there.
pub(super) async fn authorize(
    context: &ToolContext,
    target: NetworkTarget,
    action: Action,
) -> Result<(), ToolError> {
    context
        .authorize(CapabilityRequest::network(
            target,
            CapabilitySource::built_in_tool(action.name()),
        ))
        .await
        .map(|_| ())
        .map_err(|error| {
            if error.kind() == rho_sdk::AuthorizationDenialKind::Cancelled {
                ToolError::cancelled()
            } else {
                ToolError::policy_denied(&error)
            }
        })
}

#[cfg(test)]
#[path = "calls_live_tests.rs"]
mod live_tests;
