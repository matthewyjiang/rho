use std::{collections::BTreeMap, path::PathBuf};

use rho_sdk::{
    model::ToolCall,
    tool::{ToolAsset, ToolMetadata, ToolProgress},
    ToolCallId, ToolCompletion,
};

use rho_protocol::display::ToolCard;

use crate::{
    session::tree::ShownOutput,
    tools::mcp::exported_name::{McpToolIdentity, McpToolNames},
};

#[path = "interactive_presenter_script_stream.rs"]
mod script_stream;

#[path = "interactive_presenter_agent.rs"]
mod agent_format;
#[path = "interactive_presenter_codemode.rs"]
mod codemode_format;
#[path = "interactive_presenter_format.rs"]
mod format;
#[path = "interactive_presenter_message.rs"]
mod message_format;
#[path = "interactive_presenter_sessions.rs"]
mod sessions_format;
#[path = "interactive_presenter_todo.rs"]
mod todo_format;
#[path = "interactive_presenter_tool_search.rs"]
mod tool_search_format;
use format::*;
pub(crate) use format::{call_header, hosted_activity_card, surface_card};
pub(crate) use sessions_format::title_target as sessions_title_target;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ToolPresentation {
    pub(crate) card: ToolCard,
    pub(crate) image_asset: Option<ToolAsset>,
}

pub(crate) struct FinishedToolPresentation {
    pub(crate) presentation: rho_protocol::display::Presentation,
    pub(crate) image_asset: Option<ToolAsset>,
}

#[derive(Clone, Debug)]
struct ToolView {
    kind: ToolKind,
    name: String,
    arguments: serde_json::Value,
    metadata: ToolMetadata,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ToolKind {
    Advisor,
    Agent,
    Agents,
    Bash,
    PowerShell,
    Process,
    ListDir,
    Grep,
    Glob,
    ReadFile,
    WriteFile,
    Edit(rho_tools::EditFormat),
    Skill,
    WebSearch,
    FetchContent,
    GetSearchContent,
    Questionnaire,
    Todo,
    ExitPlanMode,
    /// The `ui` tool, which shows the user an A2UI surface.
    Ui,
    Sessions,
    Codemode,
    ToolSearch,
    Workflow,
    /// A tool on an MCP server. The identity comes from the session's
    /// registered names, since a capped exported name cannot be decoded.
    Mcp(McpToolIdentity),
    /// One of the browser tools, such as `navigate` or `wait`.
    Browser,
    Other,
}

impl ToolKind {
    fn from_name(name: &str, mcp_tools: &McpToolNames) -> Self {
        if let Some(format) = rho_tools::EditFormat::from_tool_name(name) {
            return Self::Edit(format);
        }
        if let Some(identity) = mcp_tools.identify(name) {
            return Self::Mcp(identity);
        }
        match name {
            "advisor" => Self::Advisor,
            "agent" => Self::Agent,
            "agents" => Self::Agents,
            "bash" => Self::Bash,
            "powershell" => Self::PowerShell,
            "process" => Self::Process,
            "list_dir" => Self::ListDir,
            "grep" => Self::Grep,
            "glob" => Self::Glob,
            "read_file" => Self::ReadFile,
            "write" => Self::WriteFile,
            "skill" => Self::Skill,
            "web_search" => Self::WebSearch,
            "fetch_content" => Self::FetchContent,
            "get_search_content" => Self::GetSearchContent,
            "questionnaire" => Self::Questionnaire,
            "todo" => Self::Todo,
            "exit_plan_mode" => Self::ExitPlanMode,
            crate::tools::ui::TOOL_NAME => Self::Ui,
            "sessions" => Self::Sessions,
            "workflow" => Self::Workflow,
            crate::tools::code_mode::CODEMODE_TOOL_NAME => Self::Codemode,
            crate::tools::code_mode::TOOL_SEARCH_NAME => Self::ToolSearch,
            name if crate::tools::is_browser_tool(name) => Self::Browser,
            // Includes saved calls to the removed hashline `edit` tool, which
            // replay as generic cards.
            _ => Self::Other,
        }
    }

    /// How many new argument bytes to wait before re-rendering a live preview.
    ///
    /// Zero re-evaluates on every delta so previews track the model as it
    /// writes; identical renders are still suppressed by `last_card`, so the
    /// stride bounds parse cost rather than update rate. Ordinary tool calls
    /// stay under [`PREVIEW_FULL_PARSE_LIMIT`] and re-render delta for delta.
    /// Codemode source uses its incremental decoder instead of this path.
    /// Oversized buffers, including long agent prompts, fall back to a coarse
    /// stride so parse cost stays linear in argument size.
    fn preview_parse_stride(&self, arguments_len: usize) -> usize {
        if matches!(self, Self::Edit(_)) && arguments_len >= EDIT_STREAM_PREVIEW_LIMIT {
            // Grow with buffer size so total parse work stays linear for long
            // streams instead of rescanning on a fixed byte interval.
            return arguments_len.max(EDIT_STREAM_PREVIEW_STRIDE);
        }
        match self {
            Self::Advisor
            | Self::Agent
            | Self::Agents
            | Self::Bash
            | Self::PowerShell
            | Self::Process
            | Self::ListDir
            | Self::Grep
            | Self::Glob
            | Self::ReadFile
            | Self::WriteFile
            | Self::Edit(_)
            | Self::Skill
            | Self::WebSearch
            | Self::FetchContent
            | Self::GetSearchContent
            | Self::Questionnaire
            | Self::Todo
            | Self::ExitPlanMode
            | Self::Ui
            | Self::Sessions
            | Self::Workflow
            | Self::Codemode
            | Self::ToolSearch
            | Self::Mcp(_)
            | Self::Browser
            | Self::Other => {
                if arguments_len < PREVIEW_FULL_PARSE_LIMIT {
                    0
                } else {
                    PREVIEW_LARGE_PARSE_STRIDE
                }
            }
        }
    }
}

/// Argument-buffer size above which live previews stop parsing every delta.
///
/// Ordinary tool calls stay far below this and re-render delta for delta. A
/// long `write` body would otherwise re-parse the whole buffer thousands
/// of times, so oversized buffers switch to [`PREVIEW_LARGE_PARSE_STRIDE`].
const PREVIEW_FULL_PARSE_LIMIT: usize = 4096;

/// Argument bytes accumulated between parses past [`PREVIEW_FULL_PARSE_LIMIT`].
const PREVIEW_LARGE_PARSE_STRIDE: usize = 4096;

/// Edit argument size above which streaming previews use a coarse stride.
///
/// The final proposal still parses the complete document once.
const EDIT_STREAM_PREVIEW_LIMIT: usize = 256 * 1024;

/// Minimum bytes between edit preview rebuilds past
/// [`EDIT_STREAM_PREVIEW_LIMIT`]. Actual intervals grow with buffer size.
const EDIT_STREAM_PREVIEW_STRIDE: usize = 64 * 1024;

#[derive(Clone, Debug, Default)]
struct StreamedPreview {
    name: Option<String>,
    arguments: String,
    next_parse_length: usize,
    last_args: Option<serde_json::Value>,
    last_card: Option<ToolCard>,
    script: script_stream::ScriptStream,
}

pub(crate) struct InteractiveToolPresenter {
    cwd: PathBuf,
    /// Identifies MCP calls, whose capped names cannot be decoded.
    mcp_tools: McpToolNames,
    calls: BTreeMap<String, ToolView>,
    streamed: BTreeMap<usize, StreamedPreview>,
    calls_shown: CallsShown,
}

/// Whether a presenter draws calls as they run or calls a session saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CallsShown {
    /// A start card may read the workspace, such as the file an edit is
    /// about to change.
    Live,
    /// Start cards come from the saved call alone, so drawing the same
    /// call again draws the same card (`saved_start_card`).
    Saved,
}

impl CallsShown {
    fn start_card(self, view: &ToolView, cwd: &std::path::Path) -> ToolCard {
        match self {
            Self::Live => start_card(view, cwd),
            Self::Saved => saved_start_card(view, cwd),
        }
    }
}

impl InteractiveToolPresenter {
    pub(crate) fn new(cwd: PathBuf, mcp_tools: McpToolNames) -> Self {
        Self {
            cwd,
            mcp_tools,
            calls: BTreeMap::new(),
            streamed: BTreeMap::new(),
            calls_shown: CallsShown::Live,
        }
    }

    /// A presenter for calls a session saved, as a replay of its transcript
    /// draws them: their cards never depend on the workspace as it is now.
    pub(crate) fn for_saved_calls(cwd: PathBuf, mcp_tools: McpToolNames) -> Self {
        Self {
            calls_shown: CallsShown::Saved,
            ..Self::new(cwd, mcp_tools)
        }
    }

    /// Adopt the session's MCP tools once they connect after construction.
    pub(crate) fn set_mcp_tools(&mut self, mcp_tools: McpToolNames) {
        self.mcp_tools = mcp_tools;
    }

    /// Discards streamed previews from the previous model step. Provider
    /// tool-call indexes restart at zero every step, so stale entries would
    /// otherwise absorb the next step's argument deltas.
    pub(crate) fn step_started(&mut self) {
        self.streamed.clear();
    }

    /// Unlike a card, typing starts on the first character, even between
    /// the progressively spaced card refreshes.
    pub(crate) fn post_has_text(&self, index: usize) -> bool {
        self.streamed.get(&index).is_some_and(|preview| {
            parse_incomplete_json(&preview.arguments).is_some_and(|args| {
                args.get("text")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|text| !text.is_empty())
            })
        })
    }

    pub(crate) fn preview(
        &mut self,
        index: usize,
        name: Option<String>,
        arguments_delta: &str,
    ) -> Option<ToolPresentation> {
        let preview = self.streamed.entry(index).or_default();
        let name_changed = name
            .as_ref()
            .is_some_and(|name| preview.name.as_ref().is_some_and(|current| current != name));
        if name_changed {
            preview.arguments.clear();
            preview.next_parse_length = 0;
            preview.last_args = None;
            preview.last_card = None;
            preview.script = script_stream::ScriptStream::default();
        }
        if let Some(name) = name {
            preview.name = Some(name);
        }
        preview.arguments.push_str(arguments_delta);
        // A provider commonly announces a call's identity before sending any
        // arguments. Keep accumulating that canonical stream state, but do not
        // render a bare card while there is nothing useful to preview.
        if preview.arguments.is_empty() {
            return None;
        }
        let name = preview.name.as_deref()?;
        if name == crate::tools::message_channel::TOOL_NAME {
            return None;
        }
        if ToolKind::from_name(name, &self.mcp_tools) == ToolKind::Codemode {
            let changed = preview.script.update(&preview.arguments);
            if !changed && preview.last_card.is_some() {
                return None;
            }
            let card = codemode_format::streaming_card(preview.script.lines());
            if preview.last_card.as_ref() == Some(&card) {
                return None;
            }
            preview.last_card = Some(card.clone());
            return Some(ToolPresentation {
                card,
                image_asset: None,
            });
        }
        if !name_changed && preview.arguments.len() < preview.next_parse_length {
            return None;
        }
        if let Some(args) = parse_incomplete_json(&preview.arguments) {
            preview.last_args = Some(args);
        }
        let kind = ToolKind::from_name(name, &self.mcp_tools);
        // Keep the last successful parse so a mid-stream incomplete fragment
        // does not wipe a useful card back to a bare header.
        let card = streaming_preview_card(
            &kind,
            name,
            preview.last_args.as_ref(),
            &self.cwd,
            rho_tools::apply_patch::ProposedDiffTrailingLine::CompleteLinesOnly,
        );
        preview.next_parse_length = preview
            .arguments
            .len()
            .saturating_add(kind.preview_parse_stride(preview.arguments.len()));
        if preview.last_card.as_ref() == Some(&card) {
            return None;
        }
        preview.last_card = Some(card.clone());
        // Streaming previews carry no notices or image assets; skip a second
        // argument parse just to assemble ToolPresentation.
        Some(ToolPresentation {
            card,
            image_asset: None,
        })
    }

    /// The card of a saved result of `call`, with the `shown` output saved
    /// for it, if any.
    pub(crate) fn historical(
        &self,
        call: &ToolCall,
        ok: bool,
        content: &str,
        shown: Option<&ShownOutput>,
    ) -> FinishedToolPresentation {
        let metadata = match shown.and_then(|shown| shown.diff.as_ref()) {
            Some(diff) => ToolMetadata::default().diff(diff),
            None => ToolMetadata::default(),
        };
        // As the live structured output of a script names its count, and
        // that of a `todo` call its list.
        let data = shown.and_then(|shown| {
            let calls = shown.script_calls;
            calls
                .map(|calls| serde_json::json!({ "calls": calls }))
                .or_else(|| shown.todo.clone())
        });
        let view = ToolView {
            kind: ToolKind::from_name(&call.name, &self.mcp_tools),
            name: call.name.clone(),
            arguments: call.arguments.clone(),
            metadata,
        };
        self.finished_presentation(&view, content, ok, data.as_ref())
    }

    pub(crate) fn proposed(&mut self, call: ToolCall) -> ToolPresentation {
        let id = call.id.clone();
        let view = ToolView {
            kind: ToolKind::from_name(&call.name, &self.mcp_tools),
            name: call.name,
            arguments: call.arguments,
            metadata: ToolMetadata::default(),
        };
        let presented = presentation(&view, self.calls_shown.start_card(&view, &self.cwd));
        self.calls.insert(id, view);
        presented
    }

    pub(crate) fn started(
        &mut self,
        call_id: ToolCallId,
        name: String,
        metadata: ToolMetadata,
    ) -> ToolPresentation {
        let id = call_id.to_string();
        // A call proposed earlier keeps its arguments; the start sets the rest.
        let view = self.calls.entry(id).or_insert_with(|| ToolView {
            kind: ToolKind::Other,
            name: String::new(),
            arguments: serde_json::Value::Object(Default::default()),
            metadata: ToolMetadata::default(),
        });
        view.kind = ToolKind::from_name(&name, &self.mcp_tools);
        view.name = name;
        view.metadata = metadata;
        presentation(view, self.calls_shown.start_card(view, &self.cwd))
    }

    pub(crate) fn updated(
        &mut self,
        call_id: &ToolCallId,
        progress: &ToolProgress,
    ) -> ToolPresentation {
        if let Some(view) = self.calls.get_mut(&call_id.to_string()) {
            if progress.metadata() != &ToolMetadata::default() {
                view.metadata = progress.metadata().clone();
            }
            let card = progress_card(Some((view, &self.cwd)), progress);
            return presentation(view, card);
        }
        let card = progress_card(None, progress);
        let view = ToolView {
            kind: ToolKind::Other,
            name: "tool".into(),
            arguments: serde_json::Value::Object(Default::default()),
            metadata: ToolMetadata::default(),
        };
        presentation(&view, card)
    }

    /// Forgets call `id`, whose start was drawn: a replay draws its result
    /// with [`Self::historical`], from the saved call.
    pub(crate) fn forget(&mut self, id: &str) {
        self.calls.remove(id);
    }

    pub(crate) fn finished(
        &mut self,
        call_id: &ToolCallId,
        result: &ToolCompletion,
    ) -> (bool, FinishedToolPresentation) {
        let mut view = self
            .calls
            .remove(&call_id.to_string())
            .unwrap_or_else(|| ToolView {
                kind: ToolKind::Other,
                name: "tool".into(),
                arguments: serde_json::Value::Object(Default::default()),
                metadata: ToolMetadata::default(),
            });
        let (ok, content, data) = match result {
            ToolCompletion::Completed(output) => {
                if output.presentation() != &ToolMetadata::default() {
                    view.metadata = output.presentation().clone();
                }
                (
                    !result.is_failure(),
                    output.content(),
                    output.structured_content(),
                )
            }
            ToolCompletion::Failure(error) => (false, error.message(), None),
            ToolCompletion::Unavailable => (false, "tool is unavailable", None),
            _ => (false, "unknown tool result", None),
        };
        (ok, self.finished_presentation(&view, content, ok, data))
    }

    /// `data` is the live structured output; replayed history has only a
    /// script's call count and a changed checklist.
    fn finished_presentation(
        &self,
        view: &ToolView,
        content: &str,
        ok: bool,
        data: Option<&serde_json::Value>,
    ) -> FinishedToolPresentation {
        if let Some(message) = message_format::finished_message(view, content, ok) {
            return FinishedToolPresentation {
                presentation: rho_protocol::display::Presentation::Notification(message),
                image_asset: None,
            };
        }
        let presented = presentation(view, finished_card(view, content, ok, &self.cwd, data));
        FinishedToolPresentation {
            // Workflow receipts keep diagnostics and artifacts behind expansion,
            // with errors promoted to facts, and so do sessions calls. Skills
            // and plan approvals also collapse to receipts, and questions
            // keep every answer, except failures use ordinary error cards.
            presentation: if matches!(view.kind, ToolKind::Workflow | ToolKind::Sessions)
                || (matches!(
                    view.kind,
                    ToolKind::Skill | ToolKind::ExitPlanMode | ToolKind::Questionnaire
                ) && ok)
            {
                rho_protocol::display::Presentation::SummaryCard(presented.card)
            } else {
                presented.card.into()
            },
            image_asset: presented.image_asset,
        }
    }
}

#[cfg(test)]
#[path = "interactive_presenter_tests.rs"]
mod tests;
