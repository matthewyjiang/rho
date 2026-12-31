//! The followed session's background work: the processes, workflow runs and
//! subagents its turns started. The daemon sends what runs each time it
//! changes ([`rho_protocol::SessionEvent::Background`]); what ended is read
//! for an open `/background` (`rho/session/background/ended`), once as it
//! opens and again with each change. Nothing here polls: how long running
//! work has run comes from the rails, which already know.

use std::collections::HashSet;

use rho_protocol::{
    BackgroundItem, BackgroundStatus, BackgroundWork, EndedBackgroundWork,
    SessionBackgroundEndedResponse,
};

use super::{agent_rail::RailState, App, DefaultTerminal};
use rho_other_agents::subagent;

/// What the daemon said about the session's background work.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum BackgroundUpdate {
    /// What runs, and what ended whose result the model was not given yet.
    Work(Vec<BackgroundWork>),
    /// What ended, or why it could not be read.
    Ended(Result<SessionBackgroundEndedResponse, String>),
    /// The stop asked for `item` failed, and `error` says so in full.
    NotStopped { item: BackgroundItem, error: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum WorkKind {
    Process,
    Agent,
    Workflow,
}

/// Names one piece of work for its whole life. A [`BackgroundItem`] does
/// not: a subagent's gains its session partway through.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct WorkId {
    pub(super) kind: WorkKind,
    pub(super) id: String,
}

impl WorkId {
    /// `None` for a kind this build does not know, which it can neither
    /// open nor stop.
    fn of(item: &BackgroundItem) -> Option<Self> {
        let (kind, id) = match item {
            BackgroundItem::Process { id } => (WorkKind::Process, id),
            BackgroundItem::Workflow { run } => (WorkKind::Workflow, run),
            BackgroundItem::Subagent { run, .. } => (WorkKind::Agent, run),
            _ => return None,
        };
        Some(Self {
            kind,
            id: id.clone(),
        })
    }

    fn item(&self) -> BackgroundItem {
        let id = self.id.clone();
        match self.kind {
            WorkKind::Process => BackgroundItem::Process { id },
            WorkKind::Workflow => BackgroundItem::Workflow { run: id },
            WorkKind::Agent => BackgroundItem::Subagent {
                run: id,
                session: None,
            },
        }
    }
}

/// Where a row's work is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkState {
    Running,
    NeedsInput,
    /// Asked to stop, and not ended yet.
    Stopping,
    Done,
    /// A process that exited by itself with a code other than 0, or with
    /// none, as one a signal ended does.
    Exited(Option<i32>),
    Failed,
    Stopped,
    /// It ended out of the daemon's sight, so how is unknown.
    Lost,
}

impl WorkState {
    fn of(work: &BackgroundWork) -> Self {
        match (work.status, work.exit_code) {
            (BackgroundStatus::Completed, None)
                if matches!(work.item, BackgroundItem::Process { .. }) =>
            {
                Self::Exited(None)
            }
            (BackgroundStatus::Completed, None | Some(0)) => Self::Done,
            (BackgroundStatus::Completed | BackgroundStatus::Failed, Some(code)) => {
                Self::Exited(Some(code))
            }
            (BackgroundStatus::Failed, None) => Self::Failed,
            (BackgroundStatus::Cancelled, _) => Self::Stopped,
            (BackgroundStatus::Lost, _) => Self::Lost,
            // As `BackgroundStatus::is_running` counts one it does not know.
            _ => Self::Running,
        }
    }

    pub(super) fn is_running(self) -> bool {
        match self {
            Self::Running | Self::NeedsInput | Self::Stopping => true,
            Self::Done | Self::Exited(_) | Self::Failed | Self::Stopped | Self::Lost => false,
        }
    }
}

/// One row of `/background`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WorkRow {
    pub(super) id: WorkId,
    pub(super) title: String,
    pub(super) state: WorkState,
    /// Seconds it has run, or ran; `None` when unknown.
    pub(super) ran: Option<u64>,
    /// Seconds since it ended, once it did and when is known.
    pub(super) ended_ago: Option<u64>,
}

/// What a rail knows of running work that the daemon's list leaves out.
#[derive(Clone, Copy, Debug, Default)]
struct LiveFacts {
    ran: Option<u64>,
    needs_input: bool,
}

/// The followed session's background work, as last heard.
#[derive(Default)]
pub(super) struct SessionBackground {
    work: Vec<BackgroundWork>,
    /// Oldest end first, as the daemon lists it; `None` before an answer.
    ended: Option<Vec<EndedBackgroundWork>>,
    /// What the person asked to stop and still runs.
    stopping: HashSet<WorkId>,
}

impl SessionBackground {
    fn update(&mut self, work: Vec<BackgroundWork>) {
        self.work = work;
        let running: HashSet<_> = self
            .running()
            .filter_map(|work| WorkId::of(&work.item))
            .collect();
        self.stopping.retain(|id| running.contains(id));
    }

    fn running(&self) -> impl Iterator<Item = &BackgroundWork> {
        self.work.iter().filter(|work| work.status.is_running())
    }

    /// Whether what ended is still being read for the first time.
    pub(super) fn ended_unread(&self) -> bool {
        self.ended.is_none()
    }

    /// What runs, oldest first of each kind, then what ended, newest first,
    /// at `now` (Unix seconds). Each piece has one row: a run followed up
    /// under its old id shows as it is now, not how it ended before.
    fn rows(&self, now: u64, live: impl Fn(&WorkId) -> LiveFacts) -> Vec<WorkRow> {
        let running = self.running().filter_map(|work| {
            let id = WorkId::of(&work.item)?;
            let facts = live(&id);
            let state = if self.stopping.contains(&id) {
                WorkState::Stopping
            } else if facts.needs_input {
                WorkState::NeedsInput
            } else {
                WorkState::Running
            };
            Some(WorkRow {
                id,
                title: work.title.clone(),
                state,
                ran: facts.ran,
                ended_ago: None,
            })
        });
        let ended = self.ended.iter().flatten().rev().filter_map(|ended| {
            Some(WorkRow {
                id: WorkId::of(&ended.work.item)?,
                title: ended.work.title.clone(),
                state: WorkState::of(&ended.work),
                ran: ended
                    .ended_at
                    .map(|ended_at| ended_at.saturating_sub(ended.started_at)),
                ended_ago: ended.ended_at.map(|ended_at| now.saturating_sub(ended_at)),
            })
        });
        let mut rows: Vec<_> = running.collect();
        let recorded: Vec<_> = ended.collect();
        // Work that just ended is here until the read that follows lists it.
        let just_ended = self
            .work
            .iter()
            .filter(|work| !work.status.is_running())
            .filter_map(|work| {
                Some(WorkRow {
                    id: WorkId::of(&work.item)?,
                    title: work.title.clone(),
                    state: WorkState::of(work),
                    ran: None,
                    ended_ago: None,
                })
            })
            .filter(|row| !recorded.iter().any(|recorded| recorded.id == row.id));
        rows.extend(just_ended);
        rows.extend(recorded);
        let mut listed = HashSet::new();
        rows.retain(|row| listed.insert(row.id.clone()));
        rows
    }

    /// Says what still runs, for the line rho leaves on exit, such as
    /// `1 process, 2 agents still running`.
    pub(super) fn still_running(&self) -> Option<String> {
        let ids: Vec<_> = self
            .running()
            .filter_map(|work| WorkId::of(&work.item))
            .collect();
        let counted: Vec<_> = [
            (WorkKind::Process, "process", "processes"),
            (WorkKind::Agent, "agent", "agents"),
            (WorkKind::Workflow, "workflow", "workflows"),
        ]
        .into_iter()
        .filter_map(
            |(kind, one, many)| match ids.iter().filter(|id| id.kind == kind).count() {
                0 => None,
                1 => Some(format!("1 {one}")),
                count => Some(format!("{count} {many}")),
            },
        )
        .collect();
        (!counted.is_empty()).then(|| format!("{} still running", counted.join(", ")))
    }
}

impl App {
    pub(super) fn show_background_update(
        &mut self,
        update: BackgroundUpdate,
        terminal: &DefaultTerminal,
    ) {
        let background = &mut self.daemon_rail.background;
        match update {
            BackgroundUpdate::Work(work) => {
                background.update(work);
                // What ended may have grown.
                if self.background_view_mut().is_some() {
                    self.read_ended_background();
                }
            }
            BackgroundUpdate::Ended(Ok(answer)) => background.ended = Some(answer.work),
            BackgroundUpdate::Ended(Err(error)) => {
                background.ended.get_or_insert_default();
                self.say_in_background_view(format!("could not list ended work: {error}"));
            }
            BackgroundUpdate::NotStopped { item, error } => {
                if let Some(id) = WorkId::of(&item) {
                    background.stopping.remove(&id);
                }
                if self.background_view_mut().is_some() {
                    self.say_in_background_view(error);
                } else {
                    self.notify_status(error);
                }
            }
        }
        self.refresh_background_view(terminal);
    }

    /// Asks for what ended; the answer arrives as
    /// [`BackgroundUpdate::Ended`].
    pub(super) fn read_ended_background(&mut self) {
        // A session not opened yet ran nothing, and one whose daemon is
        // gone has nobody to ask.
        if self.info.session.daemon.request_background_ended().is_err() {
            self.daemon_rail.background.ended.get_or_insert_default();
        }
    }

    pub(super) fn stop_background(&mut self, id: WorkId) {
        match self.info.session.daemon.stop_background(id.item()) {
            Ok(()) => {
                self.daemon_rail.background.stopping.insert(id);
            }
            Err(error) => {
                self.say_in_background_view(format!("could not stop background work: {error}"))
            }
        }
    }

    pub(super) fn background_rows(&self) -> Vec<WorkRow> {
        self.daemon_rail
            .background
            .rows(subagent::unix_now_secs(), |id| match id.kind {
                WorkKind::Process => LiveFacts {
                    ran: self
                        .process_panel
                        .process(&id.id)
                        .map(|process| process.elapsed_seconds),
                    needs_input: false,
                },
                WorkKind::Workflow => LiveFacts {
                    ran: self.workflow_panel.elapsed_seconds(&id.id),
                    needs_input: false,
                },
                WorkKind::Agent => {
                    let run = self.agent_rail.run(&id.id);
                    LiveFacts {
                        ran: run.and_then(|(_, elapsed)| elapsed),
                        needs_input: run.is_some_and(|(state, _)| state == RailState::NeedsInput),
                    }
                }
            })
    }
}

#[cfg(test)]
#[path = "daemon_background_tests.rs"]
mod tests;
