//! Parent-session delivery for finished background processes.
//!
//! Mirrors workflow and delegated-agent notifications: the manager stores a
//! terminal snapshot, and the host (the TUI, or headless delegation for ACP and
//! `rho run`) drains unobserved terminals at the next turn boundary.

use std::time::Duration;

use super::types::State;
use crate::display_transcript::NotificationRow;
use rho_protocol::display::{
    NotificationCard, NotificationDelivery, NotificationOutcome, NotificationPreview,
    NotificationSubject, NotificationTone, NotificationVisibility,
};

const MODEL_NOTIFICATION_BYTES: usize = 16 * 1024;
const OUTPUT_EXCERPT_BYTES: usize = 4 * 1024;
const NOTIFICATION_HEADER: &str = "[process notification]\n\nProcess status:\n";
const NOTIFICATION_FOOTER: &str = "\n\nAny omitted details remain available through the process tool (`poll`). This is an automated notification, not a user message. Fold the results into your ongoing work; do not poll in a loop.\n";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProcessNotification {
    pub(crate) process_id: String,
    pub(crate) command: String,
    pub(crate) state: State,
    pub(crate) exit_code: Option<i32>,
    pub(crate) output: String,
    pub(crate) terminal_detail: Option<String>,
    pub(crate) elapsed: Duration,
}

impl ProcessNotification {
    /// Transcript card for one finished process: outcome and command up front,
    /// run time beneath, any terminal detail as the body with the output after
    /// it, identity in the expandable details. Typed as one item, the
    /// process's end, about the process.
    pub(crate) fn row(&self) -> NotificationRow {
        use NotificationOutcome as Outcome;
        let (label, tone, outcome) = match (self.state, self.exit_code) {
            (State::Exited, Some(0)) => (
                "Completed".to_string(),
                NotificationTone::Success,
                Outcome::Completed,
            ),
            (State::Exited, Some(code)) => (
                format!("Failed (exit {code})"),
                NotificationTone::Error,
                Outcome::Failed,
            ),
            (State::Exited, None) => (
                "Exited without code".into(),
                NotificationTone::Warning,
                Outcome::Exited,
            ),
            (State::Terminated, _) => {
                ("Stopped".into(), NotificationTone::Accent, Outcome::Stopped)
            }
            (State::TimedOut, _) => (
                "Timed out".into(),
                NotificationTone::Warning,
                Outcome::TimedOut,
            ),
            (State::FailedToStart, _) => (
                "Failed to start".into(),
                NotificationTone::Error,
                Outcome::FailedToStart,
            ),
            (State::Starting | State::Running, _) => {
                ("Running".into(), NotificationTone::Accent, Outcome::Running)
            }
        };
        let title = format!("{label} · {}", self.command);
        let subject = NotificationSubject::Process {
            id: self.process_id.clone(),
        };
        NotificationRow::single(self.card(title, tone), subject, outcome)
    }

    fn card(&self, title: String, tone: NotificationTone) -> NotificationCard {
        NotificationCard {
            title,
            sender: "process".into(),
            recipient: "parent".into(),
            delivery: NotificationDelivery::Received,
            tone,
            preview: NotificationPreview::Truncated,
            visibility: NotificationVisibility::Conversation,
            reference: Some(self.process_id.clone()),
            subtitle: Some(format!(
                "ran {}",
                crate::subagent::format_elapsed_secs(self.elapsed.as_secs())
            )),
            body: self.terminal_detail.clone().unwrap_or_default(),
            output: (!self.output.trim().is_empty()).then(|| self.output.trim_end().to_owned()),
            details: vec![
                format!("process: {}", self.process_id),
                format!("command: {}", self.command),
                format!("exit code: {}", exit_label(self.exit_code)),
            ],
        }
    }
}

pub(crate) fn notification_prompt(notifications: &[ProcessNotification]) -> String {
    let body_budget = MODEL_NOTIFICATION_BYTES
        .saturating_sub(NOTIFICATION_HEADER.len() + NOTIFICATION_FOOTER.len());
    let body = crate::tools::notification_format::join_budgeted_sections(
        notifications.iter().map(format_notification_summary),
        "\n\n",
        body_budget,
        |remaining| format!("... {remaining} process status section(s) omitted; use process poll"),
    );
    format!("{NOTIFICATION_HEADER}{body}{NOTIFICATION_FOOTER}")
}

/// The end of `text`, where a failed command says why, in at most `budget`
/// bytes with a first line that says the start is left out.
pub(crate) fn excerpt_output(text: String, budget: usize) -> String {
    if text.len() <= budget {
        return text;
    }
    // The record may have dropped older output, so count only what it kept.
    let note = format!(
        "[start left out; `poll` from cursor 0, then each `next`, reads the {} bytes kept]\n",
        text.len()
    );
    let end = rho_tools::end_within(&text, budget.saturating_sub(note.len()));
    note + end
}

pub(crate) const fn output_excerpt_budget() -> usize {
    OUTPUT_EXCERPT_BYTES
}

fn format_notification_summary(notification: &ProcessNotification) -> String {
    let mut lines = vec![
        format!("process_id: {}", notification.process_id),
        format!("command: {}", notification.command),
        format!("state: {}", state_label(notification.state)),
        format!("exit_code: {}", exit_label(notification.exit_code)),
    ];
    if let Some(detail) = &notification.terminal_detail {
        lines.push(format!("detail: {detail}"));
    }
    if !notification.output.is_empty() {
        lines.push(String::new());
        lines.push(notification.output.clone());
    }
    lines.join("\n")
}

fn state_label(state: State) -> &'static str {
    match state {
        State::Starting => "starting",
        State::Running => "running",
        State::Exited => "exited",
        State::Terminated => "terminated",
        State::TimedOut => "timed out",
        State::FailedToStart => "failed to start",
    }
}

fn exit_label(code: Option<i32>) -> String {
    match code {
        Some(code) => code.to_string(),
        None => "none".into(),
    }
}

#[cfg(test)]
#[path = "notify_tests.rs"]
mod tests;
