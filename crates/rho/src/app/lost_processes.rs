//! The notice of the background processes a daemon's end took from a session
//! (see `app::lost_work`).

use std::fmt;

use chrono::{DateTime, Local, TimeZone};
use rho_protocol::display::{
    NotificationCard, NotificationDelivery, NotificationOutcome, NotificationPreview,
    NotificationSubject, NotificationTone, NotificationVisibility,
};
use rho_sdk::floor_char_boundary;
use serde::{Deserialize, Serialize};

use crate::{display_transcript::NotificationRow, notification_format::join_budgeted_sections};
use rho_other_agents::context_fence::MODEL_NOTIFICATION_BYTES;

/// The most of one command a notice quotes.
//
// Of 2850 process starts in a heavy user's home the longest command had 2433
// bytes and the median one 296 (`background_history::record`), so nearly all
// are quoted whole.
const COMMAND_BYTES: usize = 2048;

/// The least of a command a notice quotes, however many share it.
const LEAST_COMMAND_BYTES: usize = 200;

/// Room for what an entry has beside its command: an id of 36 bytes, the
/// labels, how it ended, and that the command was cut.
const ENTRY_FRAME_BYTES: usize = 200;

/// Room for a paragraph to say how many of its processes it left out.
const LEFT_OUT_BYTES: usize = 48;

/// What a process was to its session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LostKind {
    /// Work the session waited on.
    Task,
    /// Work that ran alongside it.
    Service,
}

/// What became of a lost process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LostEnd {
    /// The daemon ended it as it stopped or restarted, at `at` (unix
    /// seconds) when it saw that.
    ByDaemon { at: Option<u64> },
    /// The daemon ended without ending it, as in a crash: it may still run.
    OutOfSight,
    /// It exited by itself before the daemon ended, with this code.
    Exited(Option<i32>),
    /// It ran past its time limit, or never started.
    Failed,
    /// Someone stopped it before the daemon ended.
    Stopped,
}

/// One process its agent has yet to be told of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LostProcess {
    pub(crate) id: String,
    pub(crate) command: String,
    pub(crate) kind: LostKind,
    /// It waits for the session's next turn and wakes nobody: a client asked
    /// that results do, an idle unload or a turn left it untold, or no
    /// restart handed it over.
    pub(crate) held: bool,
    pub(crate) end: LostEnd,
}

impl LostProcess {
    /// Whether its exit would have woken the session.
    pub(crate) fn wakes(&self) -> bool {
        self.kind == LostKind::Task && !self.held
    }
}

/// What the model reads of `processes`.
pub(crate) fn prompt(processes: &[&LostProcess]) -> String {
    prompt_in(processes, &Local)
}

fn prompt_in<Z: TimeZone>(processes: &[&LostProcess], zone: &Z) -> String
where
    Z::Offset: fmt::Display,
{
    const HEADER: &str = "[process notification]\n\n";
    const FOOTER: &str = " This is an automated notification, not a user message.";
    // One paragraph's words for all that ended alike.
    let mut groups: Vec<(Words, Vec<&LostProcess>)> = Vec::new();
    for &process in processes {
        let words = Words::of(process.end, zone);
        match groups.iter_mut().find(|(known, _)| *known == words) {
            Some((_, alike)) => alike.push(process),
            None => groups.push((words, vec![process])),
        }
    }
    let words: usize = groups
        .iter()
        .map(|(words, _)| words.before.len() + words.after.len() + 6 + LEFT_OUT_BYTES)
        .sum();
    let room = MODEL_NOTIFICATION_BYTES.saturating_sub(HEADER.len() + FOOTER.len() + words);
    // An even share each, so that a long command hides no other process.
    let share = room / processes.len().max(1);
    let command_bytes = share
        .saturating_sub(ENTRY_FRAME_BYTES)
        .clamp(LEAST_COMMAND_BYTES, COMMAND_BYTES);
    let paragraphs: Vec<_> = groups
        .iter()
        .map(|(words, alike)| {
            let entries = join_budgeted_sections(
                alike.iter().map(|process| process.entry(command_bytes)),
                "\n\n",
                share * alike.len() + LEFT_OUT_BYTES,
                |left_out| format!("... {left_out} more process(es) left out"),
            );
            format!("{}\n\n{entries}\n\n{}", words.before, words.after)
        })
        .collect();
    format!("{HEADER}{}{FOOTER}", paragraphs.join("\n\n"))
}

/// What a notice says around the processes that ended alike.
#[derive(PartialEq, Eq)]
struct Words {
    before: String,
    after: &'static str,
}

impl Words {
    fn of<Z: TimeZone>(end: LostEnd, zone: &Z) -> Self
    where
        Z::Offset: fmt::Display,
    {
        match end {
            LostEnd::ByDaemon { at } => {
                let at = at
                    .and_then(|at| DateTime::from_timestamp(i64::try_from(at).ok()?, 0))
                    .map(|at| at.with_timezone(zone).format(" on %b %-d at %-I:%M %p").to_string())
                    .unwrap_or_default();
                Self {
                    before: format!("Rho's daemon stopped or restarted{at} and ended these background processes before they finished:"),
                    after: "Their output is gone, except what they wrote to files, and `process` no longer knows these ids. Start again what you still need, unless it may be what stopped the daemon.",
                }
            }
            LostEnd::OutOfSight => Self {
                before: "Rho's daemon ended unexpectedly and lost track of these background processes. They may still be running:".into(),
                after: "Rho can no longer read their output or stop them, and `process` no longer knows these ids. Check whether each still runs before you start it again, and whether it may be what ended the daemon.",
            },
            LostEnd::Exited(_) | LostEnd::Failed | LostEnd::Stopped => Self {
                before: "These background processes ended earlier, and Rho could not tell you until now:".into(),
                after: "Their output is gone, except what they wrote to files, and `process` no longer knows these ids.",
            },
        }
    }
}

impl LostProcess {
    /// How the process ended, where the paragraph doesn't say.
    fn result(&self) -> Option<String> {
        match self.end {
            LostEnd::ByDaemon { .. } | LostEnd::OutOfSight => None,
            LostEnd::Exited(Some(code)) => Some(format!("exited with code {code}")),
            LostEnd::Exited(None) => Some("exited without a code".into()),
            LostEnd::Failed => Some("timed out, or never started".into()),
            LostEnd::Stopped => Some("stopped by a request".into()),
        }
    }

    fn entry(&self, command_bytes: usize) -> String {
        let kind = match self.kind {
            LostKind::Task => "task",
            LostKind::Service => "service",
        };
        let mut entry = format!(
            "process_id: {}\ncommand: {}\nkind: {kind}",
            self.id,
            cut_command(&self.command, command_bytes)
        );
        if let Some(result) = self.result() {
            entry.push_str("\nresult: ");
            entry.push_str(&result);
        }
        entry
    }

    pub(crate) fn row(&self) -> NotificationRow {
        use NotificationOutcome as Outcome;
        use NotificationTone as Tone;
        let (label, tone, outcome) = match self.end {
            LostEnd::ByDaemon { .. } => (
                "Ended with the daemon".to_owned(),
                Tone::Warning,
                Outcome::Interrupted,
            ),
            LostEnd::OutOfSight => (
                "Lost with the daemon".to_owned(),
                Tone::Warning,
                Outcome::Interrupted,
            ),
            LostEnd::Exited(Some(0)) => ("Completed".to_owned(), Tone::Success, Outcome::Completed),
            LostEnd::Exited(Some(code)) => (
                format!("Failed (exit {code})"),
                Tone::Error,
                Outcome::Failed,
            ),
            LostEnd::Exited(None) => (
                "Exited without code".to_owned(),
                Tone::Warning,
                Outcome::Exited,
            ),
            LostEnd::Failed => ("Failed".to_owned(), Tone::Error, Outcome::Failed),
            LostEnd::Stopped => ("Stopped".to_owned(), Tone::Accent, Outcome::Stopped),
        };
        let card = NotificationCard {
            title: format!("{label} · {}", self.command),
            sender: "process".into(),
            recipient: "parent".into(),
            delivery: NotificationDelivery::Received,
            tone,
            preview: NotificationPreview::Truncated,
            visibility: NotificationVisibility::Conversation,
            reference: Some(self.id.clone()),
            subtitle: None,
            body: match self.end {
                LostEnd::OutOfSight => "It may still be running.".into(),
                LostEnd::ByDaemon { .. }
                | LostEnd::Exited(_)
                | LostEnd::Failed
                | LostEnd::Stopped => String::new(),
            },
            output: None,
            details: vec![
                format!("process: {}", self.id),
                format!("command: {}", self.command),
            ],
        };
        let subject = NotificationSubject::Process {
            id: self.id.clone(),
        };
        NotificationRow::single(card, subject, outcome)
    }
}

/// `command`, or its first `budget` bytes and that it was cut.
fn cut_command(command: &str, budget: usize) -> String {
    if command.len() <= budget {
        return command.to_owned();
    }
    let shown = floor_char_boundary(command, budget);
    format!(
        "{} [command cut: {shown} of {} bytes shown]",
        &command[..shown],
        command.len()
    )
}

#[cfg(test)]
#[path = "lost_processes_tests.rs"]
mod tests;
