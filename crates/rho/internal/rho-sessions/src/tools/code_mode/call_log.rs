//! Nested-call records rendered as the codemode tool's progress text, which
//! ACP and the automation protocol forward; the TUI card ignores it. The
//! failed ones also reach the model when the script gave it nothing to read, and
//! those whose command still runs always do.

use serde_json::Value;

/// Display width for one call's arguments, matching Pi's collapsed codemode
/// rows (`COLLAPSED_ARGS_CHARS = 80`). The full arguments stay in the script.
const ARGS_DISPLAY_CHARS: usize = 80;
/// Display width for a running call's latest progress line or failure reason.
const DETAIL_DISPLAY_CHARS: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NestedCallStatus {
    Running,
    Ok,
    Error,
    Cancelled,
}

/// One nested tool call made by a script, in start order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NestedCallRecord {
    pub name: String,
    /// Primary argument (or compact JSON), cut for display; empty for `{}`.
    pub args: String,
    pub status: NestedCallStatus,
    pub duration_ms: Option<u64>,
    /// Latest progress line while running, or the first line of a failure.
    pub detail: Option<String>,
    /// Why the call failed, whole.
    pub error: Option<String>,
    /// The line that says its command goes on in the background, and as what.
    pub still_running: Option<String>,
}

impl NestedCallRecord {
    /// Rows lead with the argument that names the work (`command`, `path`,
    /// `query`, ...) as plain text, the same pick MCP cards promote. Calls
    /// without one fall back to compact JSON.
    pub(super) fn running(name: &str, arguments: &Value) -> Self {
        let args = match arguments {
            Value::Object(map) if map.is_empty() => String::new(),
            Value::Null => String::new(),
            other => crate::tools::mcp::display::primary_argument(other).map_or_else(
                || cut(&other.to_string(), ARGS_DISPLAY_CHARS),
                |(_, value)| cut(&value, ARGS_DISPLAY_CHARS),
            ),
        };
        Self {
            name: name.to_owned(),
            args,
            status: NestedCallStatus::Running,
            duration_ms: None,
            detail: None,
            error: None,
            still_running: None,
        }
    }

    /// Keeps the latest progress line: the last non-blank line of `text`.
    pub(super) fn set_progress(&mut self, text: &str) {
        self.detail = text
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .map(|line| cut(line, DETAIL_DISPLAY_CHARS));
    }

    /// Keeps the failure reason, with the first non-blank line of `text` as
    /// the detail.
    pub(super) fn set_error(&mut self, text: &str) {
        self.error = Some(text.to_owned());
        self.detail = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| cut(line, DETAIL_DISPLAY_CHARS));
    }

    /// The call returned `text`, which ends with the line that its command
    /// goes on in the background: the row stays a running one and shows it.
    pub(super) fn set_still_running(&mut self, text: &str) {
        self.set_progress(text);
        self.still_running = text.lines().next_back().map(str::to_owned);
    }

    /// The call as a row names it: `bash ls -la`.
    fn call(&self) -> String {
        if self.args.is_empty() {
            self.name.clone()
        } else {
            format!("{} {}", self.name, self.args)
        }
    }

    /// One display row: `✓ bash ls -la 12ms · detail`.
    pub(super) fn row(&self) -> String {
        let marker = match self.status {
            NestedCallStatus::Running => "●",
            NestedCallStatus::Ok => "✓",
            NestedCallStatus::Error => "✗",
            NestedCallStatus::Cancelled => "⊘",
        };
        let mut row = format!("{marker} {}", self.call());
        if let Some(ms) = self.duration_ms {
            row.push(' ');
            row.push_str(&format_duration(ms));
        }
        if let Some(detail) = self.detail.as_deref().filter(|detail| !detail.is_empty()) {
            row.push_str(" · ");
            row.push_str(detail);
        }
        row
    }
}

/// What the model must know of a script's calls though the script may not say
/// it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Unsaid {
    /// The commands that still run.
    pub(super) running: Vec<RunningCall>,
    /// The calls that failed, a line each, then the first one's whole error;
    /// `None` when none did.
    pub(super) failures: Option<String>,
}

/// A nested call whose command goes on in the background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RunningCall {
    pub(super) call: String,
    /// The line of its result that says so, with the process's id.
    pub(super) line: String,
}

impl Unsaid {
    pub(super) fn of(records: &[NestedCallRecord]) -> Self {
        let running = records.iter().filter_map(|record| {
            Some(RunningCall {
                call: record.call(),
                line: record.still_running.clone()?,
            })
        });
        Self {
            running: running.collect(),
            failures: failures(records),
        }
    }
}

fn failures(records: &[NestedCallRecord]) -> Option<String> {
    let failed = || records.iter().filter(|record| record.error.is_some());
    let error = failed().next()?.error.as_deref()?;
    let calls: String = failed()
        .map(|record| format!("failed: {}\n", record.call()))
        .collect();
    Some(format!("{calls}first error:\n{error}"))
}

fn format_duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else {
        format!("{:.1}s", ms as f64 / 1000.0)
    }
}

fn cut(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
#[path = "call_log_tests.rs"]
mod tests;
