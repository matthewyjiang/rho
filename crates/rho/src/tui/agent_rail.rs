//! The agent rail: one row per child of the followed session, a subagent
//! run or a session it started, under the activity spinner.

use std::time::Duration;

use ratatui::{
    layout::Rect,
    text::{Line, Span},
};
use rho_protocol::SessionId;

use super::{
    activity,
    stacked_rail::{RailHit, RailItem, RailPointerPolicy, StackedRail},
    theme::Theme,
};
use crate::{
    subagent::{self, RunState},
    title::activity_label,
};

const OPEN_ATTACH_PICKER_ID: &str = "/attach";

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
    /// Waits on a person: a session's turn's request, or a question one of
    /// its subagents asked.
    NeedsInput,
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
            Self::Queued | Self::Starting | Self::Working | Self::NeedsInput => true,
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
            Self::Idle => "✓ idle",
            Self::Done => "✓ done",
            Self::Failed => "✗ error",
            Self::Stopped => "✗ stopped",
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

/// A child to attach, from the rail, `/attach`, or `/jobs`: a subagent run,
/// which opens read-only in place, or a session the followed session
/// started, which attaching follows (`session_attach.rs`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ChildTarget {
    Run(SubagentAttachTarget),
    Session(SessionId),
}

/// Pointer hit on the agent rail: attach a child, or open `/attach`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AgentRailTarget {
    Child(ChildTarget),
    OpenAttachPicker,
}

impl AgentRailTarget {
    pub(super) fn pointer_id(&self) -> &str {
        match self {
            Self::Child(ChildTarget::Run(target)) => target.run_id.as_str(),
            Self::Child(ChildTarget::Session(session)) => session.as_str(),
            Self::OpenAttachPicker => OPEN_ATTACH_PICKER_ID,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct AgentRail {
    rail: StackedRail<AgentRow>,
    /// The rows of the runs, then of the sessions, last shown.
    runs: Vec<AgentRow>,
    sessions: Vec<AgentRow>,
}

impl Default for AgentRail {
    fn default() -> Self {
        Self {
            rail: StackedRail::new(RailPointerPolicy::LiveAndOverflow {
                overflow_id: OPEN_ATTACH_PICKER_ID,
            }),
            runs: Vec::new(),
            sessions: Vec::new(),
        }
    }
}

impl AgentRail {
    /// Shows `snapshots`, the runs, before the sessions it shows; returns
    /// whether the rows changed.
    pub(super) fn ingest_runs(
        &mut self,
        snapshots: Vec<crate::tools::agent::SubagentSnapshot>,
    ) -> bool {
        self.runs = snapshots
            .into_iter()
            .map(|snapshot| AgentRow {
                id: snapshot.id,
                title: snapshot.title,
                state: snapshot.status.state.into(),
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

    fn show(&mut self) -> bool {
        let rows = self.runs.iter().chain(&self.sessions).cloned().collect();
        self.rail.ingest(rows)
    }

    pub(super) fn count(&self) -> usize {
        self.rail.live_count()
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

    pub(super) fn attach_target_at(
        &self,
        area: Rect,
        column: u16,
        row: u16,
    ) -> Option<AgentRailTarget> {
        match self.rail.hit_at(area, column, row)? {
            RailHit::Overflow => Some(AgentRailTarget::OpenAttachPicker),
            RailHit::Item(row_id) => self
                .rail
                .items()
                .iter()
                .find(|agent| agent.id == row_id)
                .map(|agent| {
                    AgentRailTarget::Child(match &agent.child {
                        RailChild::Run { agent_id, .. } => ChildTarget::Run(SubagentAttachTarget {
                            run_id: agent.id.clone(),
                            agent_id: agent_id.clone(),
                        }),
                        RailChild::Session { session, .. } => ChildTarget::Session(session.clone()),
                    })
                }),
        }
    }

    pub(super) fn lines(
        &self,
        width: usize,
        height: usize,
        action_hint: &str,
        continues_below: bool,
    ) -> Vec<Line<'static>> {
        if !self.rail.is_active() || width == 0 || height == 0 {
            return Vec::new();
        }

        let (rows, hidden) = self.rail.visible(height);
        let visible_count = rows.len() + usize::from(hidden.is_some());
        let mut lines = Vec::with_capacity(visible_count);
        for (index, agent) in rows.into_iter().enumerate() {
            let last = index + 1 == visible_count && !continues_below;
            let (activity_text, activity_style) = agent_activity(agent);
            lines.push(agent_line(
                agent,
                activity_text,
                activity_style,
                activity::tree_connector(last),
                width,
                self.rail.row_state(&agent.id, agent.state.is_live()),
                action_hint,
            ));
        }
        if let Some(hidden) = hidden {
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

impl RailItem for AgentRow {
    fn id(&self) -> &str {
        &self.id
    }

    fn is_live(&self) -> bool {
        self.state.is_live()
    }

    fn is_failure(&self) -> bool {
        self.state == RailState::Failed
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
            format!("⏎ {action_hint} · {elapsed}")
        }
        (activity::RailRowState::Hovered | activity::RailRowState::Pressed, None) => {
            format!("⏎ {action_hint}")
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
    let trailing = match row_state {
        activity::RailRowState::Idle => String::new(),
        activity::RailRowState::Hovered | activity::RailRowState::Pressed => {
            format!("⏎ {action_hint}")
        }
    };
    let row_style = Theme::activity_rail_row(row_state);
    activity::RailRow {
        connector,
        identity: vec![Span::styled(
            activity::overflow_label(hidden, "agent", "agents"),
            Theme::dim().patch(row_style),
        )],
        activity: "/attach".into(),
        activity_style: Theme::activity_rail_dim(),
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
        RailState::Queued | RailState::Starting | RailState::Working => Theme::text(),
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
