//! Each browser tool as an SDK tool: its input parsed before the browser
//! starts, then one function per tool on the session's tabs.

use super::inputs::{Request, TabsRequest};
use super::schema::Action;
use super::tabs::{execution, Held, SessionTabs, Tabs};
use super::text::{self, Destination, READ_LIMIT};
use super::{actions, reads, view};
use crate::browser::{connect, navigation};
use rho_browser::tab::{LoadError, Step};
use rho_sdk::model::{ImageContent, ToolSpec};
use rho_sdk::tool::{
    OperationKind, Tool, ToolAsset, ToolContext, ToolError, ToolFuture, ToolInvocation,
    ToolMetadata, ToolOutput, ToolSecurity,
};
use rho_sdk::{CapabilityKind, CapabilityRequest, CapabilitySource, NetworkTarget};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

pub(super) struct BrowserTool {
    pub(super) tabs: Arc<SessionTabs>,
    pub(super) action: Action,
    pub(super) max_output_bytes: usize,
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
            let request = match Request::parse(self.action, invocation.into_arguments())? {
                Request::Wait { seconds } => {
                    return wait(seconds, &context).await.map(Reply::into_output)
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
                authorize(&context, url.as_str()).await?;
            }
            let mut held = self.tabs.hold().await?;
            let reply = self.run(&mut held, request).await;
            after_lost_tabs(reply, held.lost_tabs)
        })
    }
}

impl BrowserTool {
    async fn run(&self, held: &mut Held<'_>, request: TabsRequest) -> Result<Reply, ToolError> {
        let tabs = &mut held.tabs;
        let limit = READ_LIMIT.min(self.max_output_bytes);
        match request {
            TabsRequest::Navigate {
                destination,
                tab_id,
            } => navigate(held, &destination, tab_id.as_deref()).await,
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
            TabsRequest::Point {
                pointer,
                target,
                modifiers,
                tab_id,
            } => {
                let open = tabs.get(tab_id.as_deref())?;
                let done = actions::point(open, pointer, &target, modifiers).await?;
                acted(tabs, tab_id.as_deref(), done).await
            }
            TabsRequest::Type { text, tab_id } => {
                let done = actions::type_text(tabs.get(tab_id.as_deref())?, &text).await?;
                acted(tabs, tab_id.as_deref(), done).await
            }
            TabsRequest::Key {
                text,
                chords,
                repeat,
                tab_id,
            } => {
                let open = tabs.get(tab_id.as_deref())?;
                let done = actions::press_keys(open, &text, &chords, repeat).await?;
                acted(tabs, tab_id.as_deref(), done).await
            }
            TabsRequest::FormInput {
                element,
                value,
                tab_id,
            } => {
                let open = tabs.get(tab_id.as_deref())?;
                let done = actions::form_input(open, &element, &value).await?;
                acted(tabs, tab_id.as_deref(), done).await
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
                let lines = tabs.lines().await;
                tabs.note_shown(&lines);
                Ok(Reply::text(text::tab_list(&lines, tabs.current())))
            }
            TabsRequest::SwitchTab { tab_id } => {
                tabs.switch(&tab_id)?;
                Ok(Reply::text(format!("Switched to tab {tab_id}")))
            }
            TabsRequest::CloseTab { tab_id } => {
                tabs.close(&tab_id).await?;
                let mut text = format!("Closed tab {tab_id}");
                if let Some(current) = tabs.current().map(str::to_owned) {
                    let lines = tabs.lines().await;
                    if tabs.note_shown(&lines) {
                        text.push_str("\n\n");
                        text.push_str(&text::tab_context(&lines, &current));
                    }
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

/// `reply` as the tool's output, telling the model first when the
/// session's earlier tabs are gone: the browser closed since its last call.
fn after_lost_tabs(
    reply: Result<Reply, ToolError>,
    lost_tabs: bool,
) -> Result<ToolOutput, ToolError> {
    const NOTICE: &str = "The browser closed since this session's last browser call (it closes after going unused for a while, and when it crashes), so the session's earlier tabs and refs are gone.";
    if !lost_tabs {
        return reply.map(Reply::into_output);
    }
    match reply {
        Ok(mut reply) => {
            reply.text = format!("{NOTICE}\n\n{}", reply.text);
            Ok(reply.into_output())
        }
        Err(error) => Err(ToolError::new(
            error.kind(),
            format!("{NOTICE}\n\n{}", error.message()),
        )),
    }
}

async fn navigate(
    held: &mut Held<'_>,
    destination: &Destination,
    tab_id: Option<&str>,
) -> Result<Reply, ToolError> {
    let tabs = &mut held.tabs;
    let open = match (tab_id, tabs.current()) {
        (None, None) => tabs.open(&held.context).await?,
        (tab_id, _) => tabs.get(tab_id)?,
    };
    let (loaded, target) = match destination {
        Destination::Url(url) => (open.load(url.as_str()).await, url.to_string()),
        Destination::Back => (open.go(Step::Back).await, "the previous page".to_owned()),
        Destination::Forward => (open.go(Step::Forward).await, "the next page".to_owned()),
        Destination::Reload => (open.go(Step::Reload).await, "the reloaded page".to_owned()),
    };
    let dialogs = text::dialogs(&open.take_dialogs());
    let unconnected = match (&loaded, destination) {
        (Err(LoadError::Failed(reason)), Destination::Url(url)) if reason == UNCONNECTED => {
            match (url.host_str(), url.port_or_known_default()) {
                (Some(host), Some(port)) => Some(connect::explain(host, port).await),
                _ => None,
            }
        }
        _ => None,
    };
    loaded.map_err(|error| navigation_failed(&target, error, unconnected, dialogs.as_deref()))?;
    let id = open.id.clone();
    let url = match open.url().await {
        url if url.is_empty() => target,
        url => url,
    };
    let mut text = format!("Navigated to {}", text::url(&url));
    if let Some(dialogs) = dialogs {
        text.push_str("\n\n");
        text.push_str(&dialogs);
    }
    let lines = tabs.lines().await;
    if tabs.note_shown(&lines) {
        text.push_str("\n\n");
        text.push_str(&text::tab_context(&lines, &id));
    }
    Ok(Reply::text(text))
}

/// `done`, what an action did on tab `tab_id`, followed by the dialogs the
/// page opened meanwhile and the tab list when it changed, such as when the
/// action navigated.
async fn acted(
    tabs: &mut Tabs,
    tab_id: Option<&str>,
    mut done: String,
) -> Result<Reply, ToolError> {
    let open = tabs.get(tab_id)?;
    let id = open.id.clone();
    if let Some(dialogs) = text::dialogs(&open.take_dialogs()) {
        done.push_str("\n\n");
        done.push_str(&dialogs);
    }
    let lines = tabs.lines().await;
    if tabs.note_shown(&lines) {
        done.push_str("\n\n");
        done.push_str(&text::tab_context(&lines, &id));
    }
    Ok(Reply::text(done))
}

/// What Chrome reports for a page whose connection rho's proxy did not
/// make, whatever the reason.
const UNCONNECTED: &str = "net::ERR_SOCKS_CONNECTION_FAILED";

/// Why navigating to `target` failed. `unconnected` says why the browser
/// could not connect, when that is why.
fn navigation_failed(
    target: &str,
    error: LoadError,
    unconnected: Option<String>,
    dialogs: Option<&str>,
) -> ToolError {
    let mut message = match error {
        LoadError::TimedOut(limit) => format!(
            "Navigation to {target} timed out after {} s, and its loading was stopped. Use screenshot or read_page to see what loaded.",
            limit.as_secs()
        ),
        // Only the browser's check on each load refuses one this way.
        LoadError::Failed(reason) if reason == "net::ERR_BLOCKED_BY_CLIENT" => format!(
            "Navigation to {target} was refused: it led to a link-local or cloud-metadata address, which the browser does not load."
        ),
        // rho's proxy did not make a connection the page needed.
        LoadError::Failed(reason) if reason == UNCONNECTED => match unconnected {
            Some(why) => format!("Navigation to {target} failed: {why}."),
            None => format!("Navigation to {target} failed: the browser could not connect."),
        },
        LoadError::Failed(reason) => format!("Navigation to {target} failed: {reason}."),
        LoadError::NoHistory(_) | LoadError::Closed | LoadError::Cdp(_) => {
            format!("Navigation to {target} failed: {error}.")
        }
    };
    if let Some(dialogs) = dialogs {
        message.push_str("\n\n");
        message.push_str(dialogs);
    }
    execution(message)
}

async fn wait(seconds: f64, context: &ToolContext) -> Result<Reply, ToolError> {
    tokio::select! {
        () = tokio::time::sleep(Duration::from_secs_f64(seconds)) => {}
        () = context.cancellation().cancelled() => return Err(ToolError::cancelled()),
    }
    Ok(Reply::text(format!("Waited {seconds} s.")))
}

/// Asks the session's permission policy whether the session may load `url`,
/// as `fetch_content` does for a URL it fetches.
async fn authorize(context: &ToolContext, url: &str) -> Result<(), ToolError> {
    context
        .authorize(CapabilityRequest::network(
            NetworkTarget::Url(url.to_owned()),
            CapabilitySource::built_in_tool(Action::Navigate.name()),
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
