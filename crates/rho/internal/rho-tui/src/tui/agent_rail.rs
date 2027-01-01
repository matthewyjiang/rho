//! The agent rail: one row per child of the followed session, a subagent
//! run or a session it started, under the activity spinner.

use std::{collections::HashMap, time::Duration};

use ratatui::{
    layout::Rect,
    text::{Line, Span},
};
use rho_protocol::SessionId;

use super::{
    activity::{self, AgentCounts},
    attach_picker::WorkspaceRunFilter,
    daemon_job::Waits,
    mouse::SessionRailPointer,
    pointer_map::Hits,
    stacked_rail::{RailItem, RailPointerPolicy, StackedRail},
    theme::Theme,
};
use rho_other_agents::subagent::{self, RunState};
use rho_sessions::title::activity_label;

const OPEN_ATTACH_PICKER_ID: &str = "/attach";
/// The id of the row the finished children fold into.
const FINISHED_ID: &str = "/attach finished";

/// One row of the agent rail: a subagent run, or a session the followed
/// session started.
#[derive(Clone, Debug, PartialEq)]
struct AgentRow {
    /// The run's id, or the session's.
    id: String,
    title: Option<String>,
    state: RailState,
    last_activity: Option<String>,
    /// How long the run, or the session's turn, ran, when known.
    elapsed_seconds: Option<u64>,
    child: RailChild,
}

impl AgentRow {
    /// The agent the row names, if any.
    fn agent(&self) -> Option<&str> {
        match &self.child {
            RailChild::Run { agent_id, .. } => Some(agent_id),
            RailChild::Session { agent, .. } => agent.as_deref(),
        }
    }
}

/// One row the rail lists: a live child, or the children that finished,
/// folded into one.
#[derive(Clone, Debug, PartialEq)]
enum RailEntry {
    Child(AgentRow),
    Finished(FinishedChildren),
}

impl RailItem for RailEntry {
    fn id(&self) -> &str {
        match self {
            Self::Child(row) => &row.id,
            Self::Finished(_) => FINISHED_ID,
        }
    }

    fn is_live(&self) -> bool {
        match self {
            Self::Child(row) => row.state.is_live(),
            Self::Finished(_) => false,
        }
    }

    fn is_failure(&self) -> bool {
        match self {
            Self::Child(row) => row.state == RailState::Failed,
            // It never competes for a slot: every other row is live.
            Self::Finished(_) => false,
        }
    }

    fn yields(&self) -> bool {
        match self {
            Self::Child(_) => false,
            // Working children fill the rail first.
            Self::Finished(_) => true,
        }
    }
}

/// The children that finished, which the rail folds into one row: how
/// many, and how many of them failed or were stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FinishedChildren {
    count: usize,
    failed: usize,
    stopped: usize,
}

impl FinishedChildren {
    /// The fold of `rows`, the children no longer live, if any.
    fn of(rows: &[AgentRow]) -> Option<Self> {
        let with = |state| rows.iter().filter(|row| row.state == state).count();
        (!rows.is_empty()).then(|| Self {
            count: rows.len(),
            failed: with(RailState::Failed),
            stopped: with(RailState::Stopped),
        })
    }
}

/// How many agents the overflow row stands for: the live children of
/// `entries` that `shown` leaves out, which its click lists. A finished
/// row it hides gave way to them, and `/attach` lists those with Ctrl-R.
fn hidden_live(entries: &[RailEntry], shown: &[&RailEntry]) -> usize {
    let live = entries.iter().filter(|entry| entry.is_live()).count();
    live - shown.iter().filter(|entry| entry.is_live()).count()
}

/// What a rail row is, which says what activating it opens.
#[derive(Clone, Debug, PartialEq)]
enum RailChild {
    /// A subagent run, with its full status for the `/attach` run card.
    Run {
        agent_id: String,
        status: Box<subagent::RunStatus>,
    },
    /// A session the followed session started, which a click follows.
    Session {
        session: SessionId,
        agent: Option<String>,
    },
}

/// What a rail row's child is doing, as its row says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RailState {
    Queued,
    Starting,
    Working,
    /// Waits on a person: a session's turn's request, a question one of
    /// its subagents asked, or something on its surfaces.
    NeedsInput,
    /// A session that waits only on sessions it asked, which were given
    /// its questions; a person may still answer them.
    AsksSession,
    /// A session between turns: the turn its parent started ended, and it
    /// can be prompted again.
    Idle,
    Done,
    Failed,
    Stopped,
}

impl RailState {
    /// Whether the child is still at work, or waits on a person to go on:
    /// such a row counts among the agents and can be clicked, and `/attach`
    /// lists it while it shows running children only.
    pub(super) fn is_live(self) -> bool {
        match self {
            Self::Queued
            | Self::Starting
            | Self::Working
            | Self::NeedsInput
            | Self::AsksSession => true,
            Self::Idle | Self::Done | Self::Failed | Self::Stopped => false,
        }
    }

    /// What the child is doing, in the words the rail and `/attach` say it:
    /// a working child's `activity` when it reported one.
    pub(super) fn label(self, activity: Option<&str>) -> &str {
        match self {
            Self::Queued => "queued",
            Self::Starting => "starting",
            Self::Working => activity_label(activity),
            Self::NeedsInput => "needs input",
            Self::AsksSession => "asks a session",
            Self::Idle => "✓ idle",
            Self::Done => "✓ done",
            Self::Failed => "✗ error",
            Self::Stopped => "✗ stopped",
        }
    }
}

impl From<Waits> for RailState {
    fn from(waits: Waits) -> Self {
        match waits {
            Waits::Person => Self::NeedsInput,
            Waits::Session => Self::AsksSession,
        }
    }
}

impl From<RunState> for RailState {
    fn from(state: RunState) -> Self {
        match state {
            RunState::Queued => Self::Queued,
            RunState::Starting => Self::Starting,
            RunState::Running => Self::Working,
            RunState::Ok => Self::Done,
            RunState::Error => Self::Failed,
            RunState::Stopped => Self::Stopped,
        }
    }
}

/// A session the followed session started, as the rail shows it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct StartedSession {
    pub(super) session: SessionId,
    /// The agent the row names, if any (see `daemon_job.rs`).
    pub(super) agent: Option<String>,
    pub(super) title: String,
    pub(super) state: RailState,
    /// How long its last turn ran, or the one under way, when known.
    pub(super) elapsed: Option<Duration>,
}

/// A clickable subagent row resolved from a pointer position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SubagentAttachTarget {
    pub(super) run_id: String,
    pub(super) agent_id: String,
}

/// A child to attach, from the rail, `/attach`, or the list of sessions: a
/// subagent run, which opens read-only in place, or a session, which
/// attaching follows (`session_attach.rs`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ChildTarget {
    Run(SubagentAttachTarget),
    Session(SessionId),
}

/// Pointer hit on the agent rail: attach a child, or open `/attach`, on
/// the running children from the overflow row, on every one, the finished
/// too, from the finished row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AgentRailTarget {
    Child(ChildTarget),
    OpenAttachPicker(WorkspaceRunFilter),
}

impl AgentRailTarget {
    pub(super) fn pointer_id(&self) -> &str {
        match self {
            Self::Child(ChildTarget::Run(target)) => target.run_id.as_str(),
            Self::Child(ChildTarget::Session(session)) => session.as_str(),
            Self::OpenAttachPicker(WorkspaceRunFilter::RunningOnly) => OPEN_ATTACH_PICKER_ID,
            Self::OpenAttachPicker(WorkspaceRunFilter::All) => FINISHED_ID,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct AgentRail {
    rail: StackedRail<RailEntry>,
    /// The rows of the runs, then of the sessions, last shown.
    runs: Vec<AgentRow>,
    sessions: Vec<AgentRow>,
}

impl Default for AgentRail {
    fn default() -> Self {
        Self {
            rail: StackedRail::new(RailPointerPolicy::OverflowOpens {
                overflow_id: OPEN_ATTACH_PICKER_ID,
            }),
            runs: Vec::new(),
            sessions: Vec::new(),
        }
    }
}

impl AgentRail {
    /// Shows `snapshots`, the runs, before the sessions it shows; `asking`
    /// says who each run with an open question waits on. Returns whether the
    /// rows changed.
    pub(super) fn ingest_runs(
        &mut self,
        snapshots: Vec<rho_sessions::tools::agent::SubagentSnapshot>,
        asking: &HashMap<String, Waits>,
    ) -> bool {
        self.runs = snapshots
            .into_iter()
            .map(|snapshot| AgentRow {
                // A run that ended waits on nobody, whatever the jobs said
                // before it did.
                state: match asking.get(&snapshot.id) {
                    Some(&waits) if !snapshot.status.state.is_terminal() => waits.into(),
                    _ => snapshot.status.state.into(),
                },
                id: snapshot.id,
                title: snapshot.title,
                last_activity: snapshot.status.last_activity.clone(),
                elapsed_seconds: Some(snapshot.elapsed.as_secs()),
                child: RailChild::Run {
                    agent_id: snapshot.agent_id,
                    status: Box::new(snapshot.status),
                },
            })
            .collect();
        self.show()
    }

    /// Drops run `id`'s row; returns whether it had one.
    pub(super) fn remove_run(&mut self, id: &str) -> bool {
        self.runs.retain(|row| row.id != id);
        self.show()
    }

    /// Shows `sessions`, the sessions the followed session started, after
    /// the runs it shows; returns whether the rows changed.
    pub(super) fn ingest_sessions(&mut self, sessions: Vec<StartedSession>) -> bool {
        self.sessions = sessions
            .into_iter()
            .map(|started| AgentRow {
                id: started.session.as_str().to_owned(),
                title: Some(started.title),
                state: started.state,
                last_activity: None,
                elapsed_seconds: started.elapsed.map(|elapsed| elapsed.as_secs()),
                child: RailChild::Session {
                    session: started.session,
                    agent: started.agent,
                },
            })
            .collect();
        self.show()
    }

    /// Shows the live rows, those that need an answer first, then the
    /// finished ones folded into one: the rail has room for few, so a child
    /// that waits on a person is not hidden behind one that doesn't, and one
    /// that ended never takes the place of one at work.
    fn show(&mut self) -> bool {
        let (mut live, finished): (Vec<_>, Vec<_>) = self
            .runs
            .iter()
            .chain(&self.sessions)
            .cloned()
            .partition(|row| row.state.is_live());
        live.sort_by_key(|row| row.state != RailState::NeedsInput);
        let entries = live
            .into_iter()
            .map(RailEntry::Child)
            .chain(FinishedChildren::of(&finished).map(RailEntry::Finished))
            .collect();
        self.rail.ingest(entries)
    }

    /// What the subagent run `id` is doing, and how many seconds it has run,
    /// when the daemon's jobs name it.
    pub(super) fn run(&self, id: &str) -> Option<(RailState, Option<u64>)> {
        let row = self.runs.iter().find(|row| row.id == id)?;
        Some((row.state, row.elapsed_seconds))
    }

    /// The live children, by what they do.
    pub(super) fn counts(&self) -> AgentCounts {
        let mut counts = AgentCounts::default();
        for row in self.runs.iter().chain(&self.sessions) {
            match row.state {
                RailState::NeedsInput => counts.needs_input += 1,
                RailState::Starting | RailState::Working => counts.working += 1,
                RailState::AsksSession => counts.asks_session += 1,
                RailState::Queued => counts.queued += 1,
                RailState::Idle | RailState::Done | RailState::Failed | RailState::Stopped => {}
            }
        }
        counts
    }

    pub(super) fn is_active(&self) -> bool {
        self.rail.is_active()
    }

    pub(super) fn desired_height(&self) -> usize {
        self.rail.desired_height()
    }

    pub(super) fn clear_pointer_state(&mut self) {
        self.rail.clear_pointer_state();
    }

    pub(super) fn clear_pressed(&mut self) {
        self.rail.clear_pressed();
    }

    /// Returns whether the hovered row changed.
    pub(super) fn set_hovered(&mut self, row_id: Option<&str>) -> bool {
        self.rail.set_hovered(row_id)
    }

    /// Returns whether the pressed row changed.
    pub(super) fn set_pressed(&mut self, row_id: Option<&str>) -> bool {
        self.rail.set_pressed(row_id)
    }

    pub(super) fn pressed_row_id(&self) -> Option<&str> {
        self.rail.pressed_id()
    }

    pub(super) fn highlighted_row(&self, height: usize) -> Option<(usize, activity::RailRowState)> {
        self.rail.highlighted_row(height)
    }

    pub(super) fn candidates(&self) -> Vec<super::attach_picker::AttachCandidate> {
        self.rail
            .live_items()
            .filter_map(|entry| match entry {
                RailEntry::Child(agent) => Some(agent),
                // Not live.
                RailEntry::Finished(_) => None,
            })
            .filter_map(|agent| match &agent.child {
                RailChild::Run { agent_id, status } => {
                    Some(super::attach_picker::AttachCandidate {
                        run_id: agent.id.clone(),
                        agent_id: agent_id.clone(),
                        elapsed_seconds: agent.elapsed_seconds.unwrap_or_default(),
                        status: (**status).clone(),
                        prompt: None,
                    })
                }
                RailChild::Session { .. } => None,
            })
            .collect()
    }

    pub(super) fn lines(
        &self,
        area: Rect,
        continues_below: bool,
        hits: &mut Hits<SessionRailPointer>,
    ) -> Vec<Line<'static>> {
        let width = usize::from(area.width);
        let height = usize::from(area.height);
        let action_hint = super::subagent_attach::ACTION_HINT;
        if !self.rail.is_active() || width == 0 || height == 0 {
            return Vec::new();
        }

        let (rows, hidden) = self.rail.visible(height);
        let visible_count = rows.len() + usize::from(hidden.is_some());
        let hidden = hidden.map(|_| hidden_live(self.rail.items(), &rows));
        let mut lines = Vec::with_capacity(visible_count);
        for (index, entry) in rows.into_iter().enumerate() {
            hits.push_row(
                area,
                index,
                SessionRailPointer::Agent(match entry {
                    RailEntry::Child(agent) => AgentRailTarget::Child(match &agent.child {
                        RailChild::Run { agent_id, .. } => ChildTarget::Run(SubagentAttachTarget {
                            run_id: agent.id.clone(),
                            agent_id: agent_id.clone(),
                        }),
                        RailChild::Session { session, .. } => ChildTarget::Session(session.clone()),
                    }),
                    RailEntry::Finished(_) => {
                        AgentRailTarget::OpenAttachPicker(WorkspaceRunFilter::All)
                    }
                }),
            );
            let connector =
                activity::tree_connector(index + 1 == visible_count && !continues_below);
            let row_state = self.rail.row_state(entry.id());
            lines.push(match entry {
                RailEntry::Finished(finished) => {
                    finished_line(*finished, connector, width, row_state, action_hint)
                }
                RailEntry::Child(agent) => {
                    let (activity_text, activity_style) = agent_activity(agent);
                    agent_line(
                        agent,
                        activity_text,
                        activity_style,
                        connector,
                        width,
                        row_state,
                        action_hint,
                    )
                }
            });
        }
        if let Some(hidden) = hidden {
            hits.push_row(
                area,
                lines.len(),
                SessionRailPointer::Agent(AgentRailTarget::OpenAttachPicker(
                    WorkspaceRunFilter::RunningOnly,
                )),
            );
            lines.push(overflow_line(
                hidden,
                activity::tree_connector(!continues_below),
                width,
                self.rail.overflow_row_state(),
                action_hint,
            ));
        }
        lines
    }
}

fn agent_line(
    agent: &AgentRow,
    activity_text: String,
    activity_style: ratatui::style::Style,
    connector: &'static str,
    width: usize,
    row_state: activity::RailRowState,
    action_hint: &str,
) -> Line<'static> {
    let elapsed = agent.elapsed_seconds.map(subagent::format_elapsed_secs);
    let trailing = match (row_state, elapsed) {
        (activity::RailRowState::Idle, elapsed) => elapsed.unwrap_or_default(),
        (activity::RailRowState::Hovered | activity::RailRowState::Pressed, Some(elapsed)) => {
            format!("{action_hint} · {elapsed}")
        }
        (activity::RailRowState::Hovered | activity::RailRowState::Pressed, None) => {
            action_hint.to_owned()
        }
    };
    let row_style = Theme::activity_rail_row(row_state);
    activity::RailRow {
        connector,
        identity: rail_identity(agent, row_style),
        activity: activity_text,
        activity_style,
        trailing,
        trailing_style: Theme::activity_rail_dim(),
        row_style,
    }
    .into_line(width)
}

fn overflow_line(
    hidden: usize,
    connector: &'static str,
    width: usize,
    row_state: activity::RailRowState,
    action_hint: &str,
) -> Line<'static> {
    summary_line(
        activity::overflow_label(hidden, "agent", "agents"),
        ("/attach".into(), Theme::activity_rail_dim()),
        connector,
        width,
        row_state,
        action_hint,
    )
}

/// The row the finished children fold into: how many, how many of them
/// failed or were stopped, and that `/attach` lists them.
fn finished_line(
    finished: FinishedChildren,
    connector: &'static str,
    width: usize,
    row_state: activity::RailRowState,
    action_hint: &str,
) -> Line<'static> {
    let FinishedChildren {
        count,
        failed,
        stopped,
    } = finished;
    let mut outcome = Vec::new();
    if failed > 0 {
        outcome.push(format!("✗ {failed} failed"));
    }
    if stopped > 0 {
        outcome.push(format!("{stopped} stopped"));
    }
    let (label, style) = match failed {
        0 if stopped == 0 => (format!("✓ {count} finished"), Theme::activity_rail_dim()),
        0 => (format!("{count} finished"), Theme::activity_rail_dim()),
        _ => (format!("{count} finished"), Theme::activity_rail_error()),
    };
    outcome.push("/attach".into());
    summary_line(
        label,
        (outcome.join(" · "), style),
        connector,
        width,
        row_state,
        action_hint,
    )
}

/// A row that stands for other children, which a click opens in `/attach`.
fn summary_line(
    label: String,
    (activity, activity_style): (String, ratatui::style::Style),
    connector: &'static str,
    width: usize,
    row_state: activity::RailRowState,
    action_hint: &str,
) -> Line<'static> {
    let trailing = match row_state {
        activity::RailRowState::Idle => String::new(),
        activity::RailRowState::Hovered | activity::RailRowState::Pressed => action_hint.to_owned(),
    };
    let row_style = Theme::activity_rail_row(row_state);
    activity::RailRow {
        connector,
        identity: vec![Span::styled(label, Theme::dim().patch(row_style))],
        activity,
        activity_style,
        trailing,
        trailing_style: Theme::activity_rail_dim(),
        row_style,
    }
    .into_line(width)
}

fn rail_identity(agent: &AgentRow, row_style: ratatui::style::Style) -> Vec<Span<'static>> {
    let mut identity = vec![Span::styled(
        activity::AGENT_GLYPH,
        Theme::text_strong().patch(row_style),
    )];
    if let Some(name) = agent.agent() {
        identity.push(Span::styled(
            name.to_owned(),
            Theme::text_strong().patch(row_style),
        ));
    }
    if let Some(title) = agent.title.as_deref().filter(|title| !title.is_empty()) {
        if agent.agent().is_some() {
            identity.push(Span::styled("  ", row_style));
        }
        identity.push(Span::styled(
            title.to_owned(),
            Theme::dim().patch(row_style),
        ));
    }
    identity
}

fn agent_activity(agent: &AgentRow) -> (String, ratatui::style::Style) {
    let style = match agent.state {
        RailState::Queued | RailState::Starting | RailState::Working | RailState::AsksSession => {
            Theme::text()
        }
        RailState::NeedsInput => Theme::warning(),
        RailState::Idle | RailState::Done => Theme::activity_rail_success(),
        RailState::Failed => Theme::activity_rail_error(),
        RailState::Stopped => Theme::activity_rail_dim(),
    };
    let label = agent.state.label(agent.last_activity.as_deref());
    (label.to_owned(), style)
}

#[cfg(test)]
#[path = "agent_rail_tests.rs"]
mod tests;
