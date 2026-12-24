use std::io::{self, IsTerminal, Write};

use crossterm::style::Stylize;
use rho_providers::model::{ModelMetadata, ModelUsage};

use super::{
    session_picker::short_session_id,
    sessions_hub_tasks::plural,
    usage_cost::{
        cache_hit_percent, display_input_tokens, format_token_count, format_usd,
        resolved_usage_cost_usd_micros, session_total_cost_usd_micros,
    },
    App,
};

/// Facts printed to stdout after the interactive TUI restores the terminal.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExitReceipt {
    session_id: String,
    title: Option<String>,
    total_cost_usd_micros: Option<u64>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_hit_percent: Option<f64>,
}

impl ExitReceipt {
    pub(super) fn capture(
        session_id: String,
        title: Option<String>,
        usage: Option<&ModelUsage>,
        model_metadata: Option<&ModelMetadata>,
        extra_cost_usd_micros: u64,
    ) -> Self {
        let main_cost =
            usage.and_then(|usage| resolved_usage_cost_usd_micros(usage, model_metadata));
        Self {
            session_id,
            title,
            total_cost_usd_micros: session_total_cost_usd_micros(main_cost, extra_cost_usd_micros),
            input_tokens: usage.and_then(display_input_tokens),
            output_tokens: usage.and_then(|usage| usage.output_tokens),
            cache_hit_percent: usage.and_then(cache_hit_percent),
        }
    }
}

/// What rho says on stdout as it leaves.
pub(crate) struct ExitReport {
    /// `None` for a session that saved nothing.
    receipt: Option<ExitReceipt>,
    /// Messages still queued, which are part of the draft now.
    queued_as_draft: usize,
    /// The background work that outlives this TUI, saved session or not:
    /// the daemon keeps a session loaded while its work runs.
    still_running: Option<String>,
}

pub(crate) fn print_exit_report(report: &ExitReport) -> io::Result<()> {
    let styled = io::stdout().is_terminal();
    let mut stdout = io::stdout();
    if let Some(receipt) = &report.receipt {
        writeln!(stdout, "{}", format_exit_receipt(receipt, styled))?;
    }
    let indent = if report.receipt.is_some() { "  " } else { "" };
    if report.queued_as_draft > 0 {
        let queued = plural(report.queued_as_draft, "queued message");
        writeln!(stdout, "{indent}{queued} kept as draft")?;
    }
    if let Some(still_running) = &report.still_running {
        writeln!(stdout, "{indent}{still_running}")?;
    }
    stdout.flush()
}

impl App {
    pub(super) fn exit_report(&self, queued_as_draft: usize) -> ExitReport {
        let receipt = self.current_session_id().map(|session_id| {
            ExitReceipt::capture(
                session_id,
                self.session_title(),
                self.usage.cumulative_usage.as_ref(),
                self.model_metadata.as_ref(),
                self.usage.extra_cost_usd_micros(),
            )
        });
        // A daemon that is gone took the session's work with it.
        let still_running = (!self.info.session.daemon.ended())
            .then(|| self.daemon_rail.background.still_running())
            .flatten();
        ExitReport {
            receipt,
            queued_as_draft,
            still_running,
        }
    }
}

/// Compact post-TUI session receipt. `styled` dims labels with ANSI.
fn format_exit_receipt(receipt: &ExitReceipt, styled: bool) -> String {
    let short_id = short_session_id(&receipt.session_id);
    let headline = receipt
        .title
        .as_deref()
        .and_then(sanitize_receipt_headline)
        .unwrap_or(short_id.clone());
    let mut lines = vec![format!("session saved: {headline}")];
    lines.push(format!(
        "  {}  rho --resume {short_id}",
        padded_label("resume", styled)
    ));
    if let Some(usage_line) = format_usage_line(receipt, styled) {
        lines.push(usage_line);
    }
    lines.join("\n")
}

fn format_usage_line(receipt: &ExitReceipt, styled: bool) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(total) = receipt.total_cost_usd_micros {
        parts.push(format_usd(total));
    }
    if let Some(tokens) = format_token_usage(receipt.input_tokens, receipt.output_tokens) {
        parts.push(tokens);
    }
    if let Some(percent) = receipt.cache_hit_percent {
        parts.push(format!("{percent:.0}% cache hit"));
    }
    (!parts.is_empty())
        .then(|| format!("  {}  {}", padded_label("usage", styled), parts.join(" · ")))
}

fn format_token_usage(input: Option<u64>, output: Option<u64>) -> Option<String> {
    match (input, output) {
        (None, None) => None,
        (Some(input), Some(output)) => Some(format!(
            "{} in / {} out",
            format_token_count(input),
            format_token_count(output)
        )),
        (Some(input), None) => Some(format!("{} in", format_token_count(input))),
        (None, Some(output)) => Some(format!("{} out", format_token_count(output))),
    }
}

/// Single-line stdout-safe title: first non-empty line, no control characters.
fn sanitize_receipt_headline(title: &str) -> Option<String> {
    let line = title.lines().map(str::trim).find(|line| !line.is_empty())?;
    let cleaned: String = line.chars().filter(|ch| !ch.is_control()).collect();
    let cleaned = cleaned.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_string())
}

fn padded_label(name: &str, styled: bool) -> String {
    let padded = format!("{name:<6}");
    if styled {
        padded.dim().to_string()
    } else {
        padded
    }
}

#[cfg(test)]
#[path = "exit_receipt_tests.rs"]
mod tests;
