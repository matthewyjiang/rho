use std::{fmt, path::PathBuf, sync::Arc};

use serde_json::Value;

use super::{text_filter::TextFilter, OperationKind, ToolFileChange};
use crate::AuthorizationError;

/// Immutable binary data produced by a tool.
///
/// Hosts may interpret assets according to their media type. The SDK does not
/// prescribe how, or whether, they are presented.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolAsset {
    media_type: String,
    bytes: Arc<[u8]>,
}

impl ToolAsset {
    pub fn new(media_type: impl Into<String>, bytes: impl Into<Arc<[u8]>>) -> Self {
        Self {
            media_type: media_type.into(),
            bytes: bytes.into(),
        }
    }

    pub fn media_type(&self) -> &str {
        &self.media_type
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Structured presentation metadata for a tool result or progress update.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolMetadata {
    operation: Option<OperationKind>,
    affected_paths: Vec<PathBuf>,
    command_summary: Option<String>,
    urls: Vec<String>,
    diff: Option<String>,
    assets: Vec<ToolAsset>,
    extras: Option<Box<MetadataExtras>>,
}

/// Rare host presentation data stays off the stack of every tool event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct MetadataExtras {
    file_changes: Vec<ToolFileChange>,
    presentation_notices: Vec<String>,
    command_line: Option<String>,
    host_terminal: Option<String>,
}

impl ToolMetadata {
    pub fn new() -> Self {
        Self::default()
    }

    /// Its text, filtered: summaries, URLs, the diff, file contents, notices,
    /// and the command line. Paths, assets, and the host terminal's id stay.
    pub(crate) fn filter_text(self, filter: &TextFilter) -> Self {
        // Destructured whole, so a field added later must say whether its
        // text is filtered.
        let Self {
            operation,
            affected_paths,
            command_summary,
            urls,
            diff,
            assets,
            extras,
        } = self;
        Self {
            operation,
            affected_paths,
            command_summary: command_summary.map(|text| filter.string(text)),
            urls: urls.into_iter().map(|url| filter.string(url)).collect(),
            diff: diff.map(|text| filter.string(text)),
            assets,
            extras: extras.map(|extras| {
                let MetadataExtras {
                    file_changes,
                    presentation_notices,
                    command_line,
                    host_terminal,
                } = *extras;
                Box::new(MetadataExtras {
                    file_changes: file_changes
                        .into_iter()
                        .map(|change| change.filter_text(filter))
                        .collect(),
                    presentation_notices: presentation_notices
                        .into_iter()
                        .map(|notice| filter.string(notice))
                        .collect(),
                    command_line: command_line.map(|text| filter.string(text)),
                    host_terminal,
                })
            }),
        }
    }

    fn extras_mut(&mut self) -> &mut MetadataExtras {
        self.extras.get_or_insert_with(Box::default)
    }

    pub fn operation(mut self, operation: OperationKind) -> Self {
        self.operation = Some(operation);
        self
    }

    pub fn affected_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.affected_paths.push(path.into());
        self
    }

    pub fn command_summary(mut self, summary: impl Into<String>) -> Self {
        self.command_summary = Some(summary.into());
        self
    }

    /// The exact command line the call runs, for hosts that show commands
    /// verbatim. Unlike [`Self::command_summary`], it is never display copy.
    pub fn command_line(mut self, command: impl Into<String>) -> Self {
        self.extras_mut().command_line = Some(command.into());
        self
    }

    pub fn url(mut self, url: impl Into<String>) -> Self {
        self.urls.push(url.into());
        self
    }

    pub fn diff(mut self, diff: impl Into<String>) -> Self {
        self.diff = Some(diff.into());
        self
    }

    /// Adds complete before/after file contents for host diff views.
    pub fn file_change(mut self, change: ToolFileChange) -> Self {
        self.extras_mut().file_changes.push(change);
        self
    }

    /// Attaches immutable binary data produced by the tool.
    pub fn asset(mut self, asset: ToolAsset) -> Self {
        self.assets.push(asset);
        self
    }

    /// The id of a host-owned terminal that shows this call's live output,
    /// for tools that run commands in a terminal the host provides. Hosts that
    /// know the id show that terminal instead of the call's text progress.
    pub fn host_terminal(mut self, terminal_id: impl Into<String>) -> Self {
        self.extras_mut().host_terminal = Some(terminal_id.into());
        self
    }

    /// Adds a host-facing notice that is not included in model-visible output.
    pub fn presentation_notice(mut self, notice: impl Into<String>) -> Self {
        self.extras_mut().presentation_notices.push(notice.into());
        self
    }

    pub fn operation_kind(&self) -> Option<&OperationKind> {
        self.operation.as_ref()
    }

    pub fn affected_paths(&self) -> &[PathBuf] {
        &self.affected_paths
    }

    pub fn command_summary_text(&self) -> Option<&str> {
        self.command_summary.as_deref()
    }

    pub fn command_line_text(&self) -> Option<&str> {
        self.extras.as_ref()?.command_line.as_deref()
    }

    pub fn host_terminal_id(&self) -> Option<&str> {
        self.extras.as_ref()?.host_terminal.as_deref()
    }

    pub fn urls(&self) -> &[String] {
        &self.urls
    }

    pub fn unified_diff(&self) -> Option<&str> {
        self.diff.as_deref()
    }

    /// Complete file changes in mutation order, independent of the patch preview.
    pub fn file_changes(&self) -> &[ToolFileChange] {
        self.extras
            .as_ref()
            .map_or(&[], |extras| &extras.file_changes)
    }

    pub fn assets(&self) -> &[ToolAsset] {
        &self.assets
    }

    pub fn presentation_notices(&self) -> &[String] {
        self.extras
            .as_ref()
            .map_or(&[], |extras| &extras.presentation_notices)
    }
}

/// Output of a completed tool call, including calls whose result reports failure.
///
/// Return `Ok(ToolOutput::text(...).failed())` for a completed failed result;
/// reserve [`ToolError`] for calls that could not produce a completed result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolOutput {
    content: String,
    metadata: ToolMetadata,
    images: Vec<crate::model::ImageContent>,
    failure: bool,
    /// Boxed: rare, and keeps `ToolCompletion` small.
    extras: Option<Box<OutputExtras>>,
}

/// Rarely present parts of a [`ToolOutput`], kept behind one allocation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct OutputExtras {
    structured: Option<Value>,
    process: Option<ProcessResult>,
}

impl ToolOutput {
    /// Every string it holds, filtered; images stay as they are.
    pub(crate) fn filter_text(self, filter: &TextFilter) -> Self {
        let Self {
            content,
            metadata,
            images,
            failure,
            extras,
        } = self;
        Self {
            content: filter.string(content),
            metadata: metadata.filter_text(filter),
            images,
            failure,
            extras: extras.map(|extras| {
                let OutputExtras {
                    structured,
                    process,
                } = *extras;
                Box::new(OutputExtras {
                    structured: structured.map(|value| filter.json(value)),
                    process: process.map(|process| process.filter_text(filter)),
                })
            }),
        }
    }

    pub fn text(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            metadata: ToolMetadata::default(),
            images: Vec::new(),
            failure: false,
            extras: None,
        }
    }

    fn extras_mut(&mut self) -> &mut OutputExtras {
        self.extras.get_or_insert_with(Box::default)
    }

    /// Marks a completed result as a failure for the model and lifecycle hooks.
    ///
    /// The call still returns `Ok` and retains its output for programmatic callers.
    /// Denials, cancellation, invalid arguments, and execution errors without a
    /// completed result must return [`ToolError`] instead.
    pub fn failed(mut self) -> Self {
        self.failure = true;
        self
    }

    /// Whether this completed result should be presented to the model as an error.
    pub fn is_failure(&self) -> bool {
        self.failure
    }

    /// Attaches a machine-readable result for programmatic callers.
    ///
    /// Retained successful content should match [`Tool::output_schema`], when
    /// declared; failed content is not constrained by that schema. Result budget
    /// limits may discard structured content, so callers must handle its absence.
    /// The model still receives [`Self::content`].
    pub fn with_structured_content(mut self, structured: Value) -> Self {
        self.extras_mut().structured = Some(structured);
        self
    }

    /// Machine-readable result, when the tool produced one.
    pub fn structured_content(&self) -> Option<&Value> {
        self.extras.as_ref()?.structured.as_ref()
    }

    pub fn metadata(mut self, metadata: ToolMetadata) -> Self {
        self.metadata = metadata;
        self
    }

    pub fn content(&self) -> &str {
        &self.content
    }

    /// Attaches images to this completed output, replacing any prior images.
    ///
    /// The runtime commits successful output's images on the model-visible
    /// [`ToolResult::images`](crate::model::ToolResult::images) as untrusted
    /// tool data. Cancelled batches and terminal settlement discard images not
    /// yet committed. Hosts read them from `ToolCompletion::Completed`; failed
    /// output retains images but does not deliver them to the model.
    pub fn with_images(mut self, images: Vec<crate::model::ImageContent>) -> Self {
        self.images = images;
        self
    }

    /// Images returned by the tool, in output order.
    pub fn images(&self) -> &[crate::model::ImageContent] {
        &self.images
    }

    pub fn presentation(&self) -> &ToolMetadata {
        &self.metadata
    }

    /// Records how the one process this call ran exited.
    ///
    /// Process-running tools attach this so observers such as lifecycle hooks
    /// read exit status and streams directly instead of parsing
    /// [`Self::content`]. The model still receives only [`Self::content`].
    pub fn with_process_result(mut self, process: ProcessResult) -> Self {
        self.extras_mut().process = Some(process);
        self
    }

    /// Exit status and streams of the process this call ran, when it ran one.
    pub fn process_result(&self) -> Option<&ProcessResult> {
        self.extras.as_ref()?.process.as_ref()
    }
}

/// Exit status and retained output of a finished process.
///
/// `stdout` and `stderr` hold what the tool retained under its own output
/// budget. Keep the end of each stream when output must be cut, because errors
/// usually come last. When output was lost, [`Self::is_truncated`] reports that
/// the streams are partial.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessResult {
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    truncated: bool,
}

impl ProcessResult {
    /// Its streams, filtered.
    pub(crate) fn filter_text(self, filter: &TextFilter) -> Self {
        let Self {
            exit_code,
            stdout,
            stderr,
            truncated,
        } = self;
        Self {
            exit_code,
            stdout: filter.string(stdout),
            stderr: filter.string(stderr),
            truncated,
        }
    }

    /// `exit_code` is `None` when the process ended without one, for example
    /// when a signal terminated it.
    pub fn new(
        exit_code: Option<i32>,
        stdout: impl Into<String>,
        stderr: impl Into<String>,
    ) -> Self {
        Self {
            exit_code,
            stdout: stdout.into(),
            stderr: stderr.into(),
            truncated: false,
        }
    }

    /// Records whether the tool lost process output to stay within its budget.
    pub fn with_truncated(mut self, truncated: bool) -> Self {
        self.truncated = truncated;
        self
    }

    pub fn exit_code(&self) -> Option<i32> {
        self.exit_code
    }

    pub fn stdout(&self) -> &str {
        &self.stdout
    }

    pub fn stderr(&self) -> &str {
        &self.stderr
    }

    /// Whether the tool kept only part of what the process wrote.
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }
}

/// Tool failure category independent of an implementation's internal errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ToolErrorKind {
    InvalidArguments,
    Execution,
    PolicyDenied,
    Cancelled,
}

/// Sanitized failure returned by a tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolError {
    kind: ToolErrorKind,
    message: String,
}

impl ToolError {
    /// Its message, filtered.
    pub(crate) fn filter_text(self, filter: &TextFilter) -> Self {
        let Self { kind, message } = self;
        Self {
            kind,
            message: filter.string(message),
        }
    }

    pub fn new(kind: ToolErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn kind(&self) -> ToolErrorKind {
        self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn policy_denied(error: &AuthorizationError) -> Self {
        Self::new(
            ToolErrorKind::PolicyDenied,
            format!(
                "{} capability denied: {}",
                error.capability().label(),
                error.message()
            ),
        )
    }

    pub fn cancelled() -> Self {
        Self::new(ToolErrorKind::Cancelled, "tool call cancelled")
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "tool failed: {}", self.message)
    }
}

impl std::error::Error for ToolError {}
