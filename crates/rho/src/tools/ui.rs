//! The `ui` tool: shows the user an A2UI surface the model wrote in A2UI
//! Express, and can wait for what the user does on it.
//!
//! The surface reaches clients as presentation metadata, which the model
//! never reads: its result is the surface's id, or the user's action.

use std::sync::Arc;

use rho_sdk::{
    model::ToolSpec,
    tool::{
        Tool, ToolAsset, ToolContext, ToolError, ToolErrorKind, ToolFuture, ToolInvocation,
        ToolMetadata, ToolOutput, ToolProgress, ToolSecurity,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::code_mode::ContextExposure;
use super::sdk_registry::{IdleDelivery, ToolBundle, ToolCaller};
use crate::session::tree::ShownSurface;

mod answer_card;
mod answers;
mod carry;
mod host;
mod notation;
mod reach;
mod whole;

#[cfg(test)]
pub(crate) use host::express_prompt;
pub(crate) use notation::notation_note;
#[cfg(test)]
pub(crate) use notation::notation_part;

pub(crate) use answer_card::answered_row;
pub(crate) use answers::SurfaceAnswer;
pub(crate) use host::{
    children as surface_children, surface_processor, Found, SurfaceAction, SurfaceContent,
    SurfaceHost, SurfaceRequest, SurfaceViewer, WaitingItem, WaitingItemId,
};
pub(crate) use reach::Components;
pub(crate) use whole::{deletion, whole_surface};

pub(crate) const TOOL_NAME: &str = "ui";

/// The longest Express block a call takes.
const MAX_EXPRESS_BYTES: usize = 64 * 1024;

/// The longest surface id a call may name.
const MAX_SURFACE_ID_BYTES: usize = 64;

/// The media type of the [`ToolAsset`] that carries what a call showed: a
/// [`ReportedSurface`] as JSON.
const SURFACE_MEDIA_TYPE: &str = "application/vnd.rho.a2ui-surface+json";

/// How the error of a call that showed its surface and then stopped
/// waiting on it begins. A session saves a call's result as text alone, so
/// this is what tells replay the call showed something ([`showed`]).
const STOPPED_WAITING: &str = "stopped waiting on surface ";

/// Whether a `ui` call whose saved result is `result` showed its surface.
/// One that succeeded did, and so did one that stopped waiting for the
/// user, as when its turn was cancelled: the user had the surface by
/// then. A call that was refused, or interrupted before it ran, showed
/// nothing.
pub(crate) fn showed(result: &rho_sdk::model::ToolResult) -> bool {
    !result.is_failure() || result.content.starts_with(STOPPED_WAITING)
}

fn stopped_waiting(surface: &str, why: &str) -> ToolError {
    ToolError::new(
        ToolErrorKind::Execution,
        format!("{STOPPED_WAITING}`{surface}`: {why}"),
    )
}

/// A surface as the `ui` call that showed it reports it. A `codemode` script
/// passes its calls' reports on as its own, so a report names its call.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ReportedSurface {
    /// Whether the call still waits for the user to act on the surface.
    pub(crate) waiting: bool,
    pub(crate) shown: Arc<ShownSurface>,
}

impl ReportedSurface {
    /// The surface `metadata` carries, if a `ui` call reported one.
    pub(crate) fn of(metadata: &ToolMetadata) -> Option<Self> {
        metadata
            .assets()
            .iter()
            .find(|asset| asset.media_type() == SURFACE_MEDIA_TYPE)
            .and_then(|asset| serde_json::from_slice(asset.bytes()).ok())
    }

    pub(crate) fn metadata(&self) -> Result<ToolMetadata, ToolError> {
        let report = serde_json::to_vec(self)
            .map_err(|error| ToolError::new(ToolErrorKind::Execution, error.to_string()))?;
        Ok(ToolMetadata::new().asset(ToolAsset::new(SURFACE_MEDIA_TYPE, report)))
    }
}

/// The surface call `call` itself showed, if `metadata` reports it.
pub(crate) fn shown_surface(
    metadata: &ToolMetadata,
    call: &str,
) -> Option<rho_protocol::ToolContent> {
    ReportedSurface::of(metadata)
        .filter(|report| report.shown.call == call)
        .map(|report| surface_item(&report.shown))
}

/// `shown` as its call's content carries it.
pub(crate) fn surface_item(shown: &ShownSurface) -> rho_protocol::ToolContent {
    rho_protocol::ToolContent::Surface {
        surface: shown.surface.clone(),
        messages: shown.messages.clone(),
    }
}

/// What a `ui` call asks for, as both the live call and a reload's replay
/// read it.
#[derive(Debug)]
enum Call {
    /// The A2UI Express notation, some 16,000 characters, which would cost
    /// every request if the description or the instructions held it. It
    /// shows nothing, whatever else the call gives. `part` counts from 1.
    Notation {
        part: usize,
    },
    Show(Arguments),
}

impl Call {
    fn parse(arguments: &Value) -> Result<Self, String> {
        if arguments.get("notation").and_then(Value::as_bool) == Some(true) {
            let part = match arguments.get("part") {
                None | Some(Value::Null) => 1,
                Some(part) => part
                    .as_u64()
                    .and_then(|part| usize::try_from(part).ok())
                    .ok_or_else(|| "part must be a whole number from 1".to_owned())?,
            };
            return Ok(Self::Notation { part });
        }
        Arguments::parse(arguments).map(Self::Show)
    }
}

/// A `ui` call's arguments for a surface.
#[derive(Debug)]
struct Arguments {
    request: SurfaceRequest,
    wait: bool,
}

impl Arguments {
    fn parse(arguments: &Value) -> Result<Self, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            express: String,
            #[serde(default)]
            surface: Option<String>,
            #[serde(default)]
            wait: bool,
            /// `false`: [`Call::parse`] took a `true` already.
            #[serde(default, rename = "notation")]
            _notation: bool,
            /// Only a call for the notation has a part.
            #[serde(default, rename = "part")]
            _part: serde::de::IgnoredAny,
        }
        let Raw {
            express,
            surface,
            wait,
            _notation,
            _part,
        } = Raw::deserialize(arguments).map_err(|error| error.to_string())?;
        if express.trim().is_empty() {
            return Err("express must be a non-empty A2UI Express block".to_owned());
        }
        if express.len() > MAX_EXPRESS_BYTES {
            return Err(format!(
                "express is {} bytes; the limit is {MAX_EXPRESS_BYTES}",
                express.len()
            ));
        }
        if let Some(surface) = &surface {
            let plain = surface
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
            if surface.is_empty() || surface.len() > MAX_SURFACE_ID_BYTES || !plain {
                return Err(format!(
                    "surface must be 1 to {MAX_SURFACE_ID_BYTES} letters, digits, `-`, `_` or `.`"
                ));
            }
        }
        Ok(Self {
            request: SurfaceRequest { express, surface },
            wait,
        })
    }
}

struct UiTool {
    surfaces: SurfaceHost,
    description: String,
    /// The longest result, in bytes, the caller keeps whole, if it has one.
    result_limit: Option<usize>,
}

impl Tool for UiTool {
    fn spec(&self) -> ToolSpec {
        let mut input_schema = json!({
            "type": "object",
            "properties": {
                "express": {
                    "type": "string",
                    "description": "The A2UI Express block.",
                },
                "surface": {
                    "type": "string",
                    "description": "The surface to create or update; omit it for a new id.",
                },
                "wait": {
                    "type": "boolean",
                    "description": "Return the user's next action on the surface instead of returning at once.",
                },
                "notation": {
                    "type": "boolean",
                    "description": "Return the A2UI Express notation and show nothing.",
                },
            },
            "required": [],
            "additionalProperties": false,
        });
        if notation::is_split(self.result_limit) {
            input_schema["properties"]["part"] = json!({
                "type": "integer",
                "minimum": 1,
                "description": "With `notation`, the part of it to return; the first without this.",
            });
        }
        ToolSpec {
            name: TOOL_NAME.into(),
            description: self.description.clone(),
            input_schema,
        }
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([])
    }

    fn call<'a>(&'a self, invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            let call_id = invocation.id().clone();
            let invalid = |message| ToolError::new(ToolErrorKind::InvalidArguments, message);
            let Arguments { request, wait } =
                match Call::parse(&invocation.into_arguments()).map_err(invalid)? {
                    Call::Notation { part } => {
                        return notation::notation_part(self.result_limit, part)
                            .map(ToolOutput::text)
                            .map_err(invalid);
                    }
                    Call::Show(arguments) => arguments,
                };
            let (content, waiting) = if wait {
                let (content, waiting) = self
                    .surfaces
                    .show_waiting(call_id.as_str(), &request)
                    .map_err(invalid)?;
                (content, Some(waiting))
            } else {
                let content = self
                    .surfaces
                    .show(call_id.as_str(), &request)
                    .map_err(invalid)?;
                (content, None)
            };
            let count = self.surfaces.showed(&content.surface);
            let shown = Arc::new(ShownSurface {
                call: call_id.to_string(),
                surface: content.surface.clone(),
                messages: content.messages.clone(),
            });
            let report = |waiting| {
                let shown = Arc::clone(&shown);
                ReportedSurface { waiting, shown }.metadata()
            };
            let metadata = report(/*waiting*/ false)?;
            let Some(mut waiting) = waiting else {
                // The count says what the agent marked, so one that forgot
                // the mark of a question sees it.
                let mut result = json!({ "surfaceId": content.surface, "waiting": count });
                if !content.removed.is_empty() {
                    result["removed"] = json!(content.removed);
                }
                return Ok(ToolOutput::text(result.to_string()).metadata(metadata));
            };
            // The user has to see the surface to act on it, so clients get
            // it now, while the call still runs.
            context
                .progress()
                .send(
                    ToolProgress::new(format!("waiting on surface {}", content.surface))
                        .with_metadata(report(/*waiting*/ true)?),
                )
                .await;
            // The user saw the surface, so a wait that ends early says so
            // instead of ending as a call interrupted before it ran, which
            // showed nothing. An action that arrived as the turn was
            // cancelled goes back to the session when `waiting` drops.
            let action = tokio::select! {
                biased;
                () = context.cancellation().cancelled() => {
                    return Err(stopped_waiting(&content.surface, "the turn was cancelled"));
                }
                action = waiting.action() => action.map_err(|_| {
                    stopped_waiting(&content.surface, "another call waits on it now, or the conversation moved to another branch")
                })?,
            };
            Ok(ToolOutput::text(action.action.to_string()).metadata(metadata))
        })
    }
}

/// How an agent of another runtime is told what `ui` does, with how an
/// action taken after the call returned reaches it, as `idle` says.
fn external_agent_description(idle: IdleDelivery) -> String {
    let delivery = idle.clause();
    let when_to_wait = match idle {
        IdleDelivery::WakeTurn => "",
        IdleDelivery::NextPrompt => {
            "Use `wait: true` when you can't go on without the user's answer. "
        }
    };
    let notation = notation_note(TOOL_NAME);
    format!(
        "Show the user a small interface in rho's transcript, \
     such as a confirmation, a form or a result card, written in A2UI Express, and optionally \
     wait for what they do on it.\n\n\
     One call shows or updates one surface. The `surface` argument names the block's default \
     surface; without it a new surface gets an id, which the result returns as `surfaceId`. \
     The result's `waiting` counts the surface's parts marked `waits` that wait for the user. An \
     update removes the components that `root` no longer reaches, and the result's `removed` names \
     them. With `wait: true` the result is the user's next action on the surface instead: its \
     `name`, `sourceComponentId` and resolved `context`. Give each button an event action, so the \
     action tells you what the user chose. {when_to_wait}An action taken after the call returned is \
     delivered as a result naming the surface. \
     {delivery} Function calls to the client are not available.\n\n\
     {notation}"
    )
}

/// The `ui` tool over a session's surfaces.
pub(super) struct UiBundle {
    tools: Vec<Arc<dyn Tool>>,
}

impl UiBundle {
    /// The `ui` tool over `surfaces`, described for `caller`, which keeps
    /// results of at most `result_limit` bytes whole, if it has a limit.
    pub(super) fn new(
        surfaces: SurfaceHost,
        caller: ToolCaller,
        result_limit: Option<usize>,
    ) -> Self {
        let description = match caller {
            ToolCaller::RhoLoop => rho_loop_description(),
            ToolCaller::ExternalAgent(idle) => external_agent_description(idle),
        };
        Self {
            tools: vec![Arc::new(UiTool {
                surfaces,
                description,
                result_limit,
            })],
        }
    }
}

/// What `ui` does for rho's own loop.
fn rho_loop_description() -> String {
    String::from(
        "Show the user a confirmation, form or result card in the transcript, written in \
         A2UI Express. One call shows or updates one surface; the result returns its \
         `surfaceId`, and as `waiting` how many of its parts marked `waits` wait for the \
         user. An update removes the components that `root` no longer reaches, and \
         the result's `removed` names them. With `wait: true` it returns the user's next \
         action instead: its `name`, `sourceComponentId` and `context`. Give each button an \
         event action. An action taken later reaches you as a message naming the surface. \
         Client function calls are not available.\n\n\
         Call `ui` with `notation: true` once before your first surface: it returns the \
         notation and shows nothing.",
    )
}

impl ToolBundle for UiBundle {
    fn tools(&self) -> &[Arc<dyn Tool>] {
        &self.tools
    }

    fn context_exposure(&self) -> ContextExposure {
        ContextExposure::Kept
    }
}
