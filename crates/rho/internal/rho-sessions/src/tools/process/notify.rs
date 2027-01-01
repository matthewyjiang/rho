//! Parent-session delivery for finished background processes.
//!
//! Mirrors workflow and delegated-agent notifications: the manager stores a
//! terminal snapshot, and the host (the TUI, or headless delegation for ACP and
//! `rho run`) drains unobserved terminals at the next turn boundary.

use std::time::Duration;

use super::{handover::SILENCE_LIMIT, types::State};
use crate::display_transcript::NotificationRow;
use rho_protocol::display::{
    NotificationCard, NotificationDelivery, NotificationOutcome, NotificationPreview,
    NotificationSubject, NotificationTone, NotificationVisibility,
};

const MODEL_NOTIFICATION_BYTES: usize = 16 * 1024;
const OUTPUT_EXCERPT_BYTES: usize = 4 * 1024;
const NOTIFICATION_HEADER: &str = "[process notification]\n\nProcess status:\n";
const NOTIFICATION_FOOTER: &str = "\n\nAny omitted details remain available through the process tool (`poll`). This is an automated notification, not a user message. Fold the results into your ongoing work; do not poll in a loop.\n";

/// What the agent is told of a process: its end, or, when `state` is a live
/// one, that it was silent for [`SILENCE_LIMIT`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessNotification {
    pub(crate) process_id: String,
    pub(crate) command: String,
    pub(crate) title: Option<String>,
    pub(crate) state: State,
    pub(crate) exit_code: Option<i32>,
    pub(crate) output: String,
    pub(crate) terminal_detail: Option<String>,
    /// A line for the agent above the output, which cards don't show.
    pub(crate) note: Option<String>,
    pub(crate) elapsed: Duration,
}

impl ProcessNotification {
    /// That a process, which still runs, prints nothing.
    pub(super) fn silent(
        process_id: String,
        command: String,
        title: Option<String>,
        state: State,
        elapsed: Duration,
    ) -> Self {
        Self {
            process_id,
            command,
            title,
            state,
            exit_code: None,
            output: String::new(),
            terminal_detail: None,
            note: None,
            elapsed,
        }
    }

    pub(super) fn is_of_silence(&self) -> bool {
        self.state.is_live()
    }

    /// Transcript card for one finished process: outcome and command up front,
    /// run time beneath, any terminal detail as the body with the output after
    /// it, identity in the expandable details. Typed as one item, the
    /// process's end or silence, about the process.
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
                ("Silent".into(), NotificationTone::Warning, Outcome::Running)
            }
        };
        // Plain clients such as ACP get the card without its details. Only
        // the typed item, used for a compact transcript row, takes the name.
        let title = format!("{label} · {}", self.command);
        let subject = NotificationSubject::Process {
            id: self.process_id.clone(),
        };
        let text = self
            .title
            .as_ref()
            .map_or_else(|| title.clone(), |name| format!("{label} · {name}"));
        let item =
            crate::notification_info::notification_item(outcome, tone, subject.clone(), text);
        NotificationRow::typed(self.card(title, tone), subject, vec![item])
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
                "{} {}",
                if self.is_of_silence() {
                    "running"
                } else {
                    "ran"
                },
                rho_other_agents::subagent::format_elapsed_secs(self.elapsed.as_secs())
            )),
            body: if self.is_of_silence() {
                format!("printed nothing for {}", silence_in_words())
            } else {
                self.terminal_detail.clone().unwrap_or_default()
            },
            output: (!self.output.trim().is_empty()).then(|| self.output.trim_end().to_owned()),
            details: [
                Some(format!("process: {}", self.process_id)),
                Some(format!("command: {}", self.command)),
                (!self.is_of_silence())
                    .then(|| format!("exit code: {}", exit_label(self.exit_code))),
            ]
            .into_iter()
            .flatten()
            .collect(),
        }
    }
}

pub(crate) fn notification_prompt(notifications: &[ProcessNotification]) -> String {
    let body_budget = MODEL_NOTIFICATION_BYTES
        .saturating_sub(NOTIFICATION_HEADER.len() + NOTIFICATION_FOOTER.len());
    let body = crate::notification_format::join_budgeted_sections(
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

fn silence_in_words() -> String {
    format!("{} minutes", SILENCE_LIMIT.as_secs() / 60)
}

/// The first line of `command`, short enough to name it beside its id.
fn command_name(command: &str) -> String {
    const MOST_CHARS: usize = 120;
    let line = command.trim().lines().next().unwrap_or_default();
    let name: String = line.chars().take(MOST_CHARS).collect();
    if name.len() < command.trim().len() {
        name + "…"
    } else {
        name
    }
}

fn format_notification_summary(notification: &ProcessNotification) -> String {
    if notification.is_of_silence() {
        return format!(
            "Process {} (`{}`) still runs and printed nothing for {}. Check it, stop it, or leave it. You won't be told again before it ends.",
            notification.process_id,
            command_name(&notification.command),
            silence_in_words(),
        );
    }
    let mut lines = vec![
        format!("process_id: {}", notification.process_id),
        format!("command: {}", notification.command),
        format!("state: {}", state_label(notification.state)),
        format!("exit_code: {}", exit_label(notification.exit_code)),
    ];
    if let Some(detail) = &notification.terminal_detail {
        lines.push(format!("detail: {detail}"));
    }
    lines.extend(notification.note.clone());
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
