//! The background processes a daemon's end took from a session before its
//! agent heard how they ended, told to that agent once.
//!
//! The daemon keeps on disk which of a session's processes its agent has yet
//! to be told of (see `daemon_host::sessions::background_history`). What an
//! earlier daemon left there waits in the session's [`LostInbox`], and goes
//! the way every result of a session's background work does (see
//! `app::boundary_sources`): the next turn takes it at its first boundary,
//! whatever started that turn. A lost task also wakes the session, as its
//! exit would have; a lost service does not. It leaves the disk once the
//! conversation is saved with it (see [`ReadEnds`]), so a daemon that ends
//! before then tells it after all.

use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use chrono::{DateTime, Local, TimeZone};
use rho_protocol::display::{
    NotificationCard, NotificationDelivery, NotificationOutcome, NotificationPreview,
    NotificationSubject, NotificationTone, NotificationVisibility,
};
use rho_sdk::floor_char_boundary;
use serde::{Deserialize, Serialize};

use crate::{
    display_transcript::NotificationRow,
    tools::{
        notification_format::{join_budgeted_sections, MODEL_NOTIFICATION_BYTES},
        process::ProcessManager,
    },
};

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
    /// A client had asked that the session's results wait for its next turn.
    pub(crate) held: bool,
    pub(crate) end: LostEnd,
}

impl LostProcess {
    /// Whether its exit would have woken the session.
    pub(crate) fn wakes(&self) -> bool {
        self.kind == LostKind::Task && !self.held
    }
}

/// A session's lost processes until a turn takes them. Cheap to clone;
/// clones, and every load of the session, share them.
#[derive(Clone)]
pub(crate) struct LostInbox(Arc<Shared>);

/// Runs with the processes the saved conversation has.
type OnTold = dyn Fn(&[LostProcess]) + Send + Sync;

struct Shared {
    waiting: Mutex<Waiting>,
    /// Records that the saved conversation has these.
    told: Box<OnTold>,
}

#[derive(Default)]
struct Waiting {
    processes: Vec<LostProcess>,
    /// Those a turn read, until the conversation is saved with them.
    read: Vec<LostProcess>,
    may_wake: bool,
}

impl LostInbox {
    /// `processes` wait, and wake nothing before [`Self::set_may_wake`].
    /// `told` runs with those a turn read, once that is saved.
    pub(crate) fn new(
        processes: Vec<LostProcess>,
        told: impl Fn(&[LostProcess]) + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Shared {
            waiting: Mutex::new(Waiting {
                processes,
                read: Vec::new(),
                may_wake: false,
            }),
            told: Box::new(told),
        }))
    }

    fn waiting(&self) -> MutexGuard<'_, Waiting> {
        // Each change is one field write or one append.
        self.0
            .waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether anything waits for the session's next turn.
    pub(crate) fn has_any(&self) -> bool {
        !self.waiting().processes.is_empty()
    }

    /// Whether a lost task waits, whose exit would have woken the session.
    pub(crate) fn has_task(&self) -> bool {
        self.waiting().processes.iter().any(LostProcess::wakes)
    }

    /// Whether the session may be woken for a lost task: not one the person
    /// is through with.
    pub(crate) fn set_may_wake(&self, may_wake: bool) {
        self.waiting().may_wake = may_wake;
    }

    /// Whether what waits wakes the idle session.
    pub(crate) fn wakes(&self) -> bool {
        let waiting = self.waiting();
        waiting.may_wake && waiting.processes.iter().any(LostProcess::wakes)
    }

    /// Takes what waits, for a turn to read.
    pub(crate) fn take(&self) -> LostBatch {
        LostBatch(std::mem::take(&mut self.waiting().processes))
    }

    /// Puts back what no turn read.
    pub(crate) fn restore(&self, batch: &mut LostBatch) {
        self.waiting().processes.append(&mut batch.0);
    }

    /// A turn read them.
    pub(crate) fn commit(&self, batch: &mut LostBatch) {
        self.waiting().read.append(&mut batch.0);
    }

    /// Whether a client asked that the session's results wait for its next
    /// turn.
    pub(crate) fn set_held(&self, held: bool) {
        for process in &mut self.waiting().processes {
            process.held = held;
        }
    }

    /// The conversation was saved with what turns read so far.
    fn conversation_saved(&self) {
        let read = std::mem::take(&mut self.waiting().read);
        if !read.is_empty() {
            (self.0.told)(&read);
        }
    }
}

/// Where a session's agent reads how its processes ended: this daemon's and
/// an earlier one's. A save of its conversation settles those it read, which
/// a later daemon then does not tell again. Settling them as the agent reads
/// them would lose those of a daemon that dies before the save.
#[derive(Clone)]
pub(crate) struct ReadEnds {
    pub(crate) processes: Option<ProcessManager>,
    pub(crate) lost: Option<LostInbox>,
}

impl ReadEnds {
    /// The conversation was saved with all the agent read so far.
    pub(crate) fn conversation_saved(&self) {
        if let Some(processes) = &self.processes {
            processes.conversation_saved();
        }
        self.notices_saved();
    }

    /// The conversation was saved with the notices of lost processes a turn
    /// took, but maybe not with every answer its calls got.
    pub(crate) fn notices_saved(&self) {
        if let Some(lost) = &self.lost {
            lost.conversation_saved();
        }
    }
}

impl fmt::Debug for LostInbox {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("LostInbox").finish_non_exhaustive()
    }
}

/// The lost processes one turn takes at once.
#[derive(Debug, Default)]
pub(crate) struct LostBatch(Vec<LostProcess>);

impl LostBatch {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What the model reads.
    pub(crate) fn prompt(&self) -> String {
        self.prompt_in(&Local)
    }

    fn prompt_in<Z: TimeZone>(&self, zone: &Z) -> String
    where
        Z::Offset: fmt::Display,
    {
        const HEADER: &str = "[process notification]\n\n";
        const FOOTER: &str = " This is an automated notification, not a user message.";
        // One paragraph's words for all that ended alike.
        let mut groups: Vec<(Words, Vec<&LostProcess>)> = Vec::new();
        for process in &self.0 {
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
        let share = room / self.0.len().max(1);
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

    /// A card for each process.
    pub(crate) fn rows(&self) -> impl Iterator<Item = NotificationRow> + '_ {
        self.0.iter().map(LostProcess::row)
    }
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
        const GONE: &str = "Their output is gone, except what they wrote to files, and `process` no longer knows these ids. Start again what you still need, unless it may be what stopped the daemon.";
        match end {
            LostEnd::ByDaemon { at } => {
                let at = at
                    .and_then(|at| DateTime::from_timestamp(i64::try_from(at).ok()?, 0))
                    .map(|at| at.with_timezone(zone).format(" on %b %-d at %-I:%M %p").to_string())
                    .unwrap_or_default();
                Self {
                    before: format!("Rho's daemon stopped or restarted{at} and ended these background processes before they finished:"),
                    after: GONE,
                }
            }
            LostEnd::OutOfSight => Self {
                before: "Rho's daemon ended unexpectedly and lost track of these background processes. They may still be running:".into(),
                after: "Rho can no longer read their output or stop them, and `process` no longer knows these ids. Check whether each still runs before you start it again, and whether it may be what ended the daemon.",
            },
            LostEnd::Exited(_) | LostEnd::Failed | LostEnd::Stopped => Self {
                before: "These background processes ended before Rho's daemon did, which ended before it could tell you:".into(),
                after: GONE,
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

    fn row(&self) -> NotificationRow {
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
