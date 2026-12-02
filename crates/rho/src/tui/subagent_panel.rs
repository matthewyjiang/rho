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
struct RunningSubagent {
    /// The run's id, or the session's.
    id: String,
    title: Option<String>,
    state: RailState,
    last_activity: Option<String>,
    /// How long the run, or the session's turn, ran, when known.
    elapsed_seconds: Option<u64>,
    child: RailChild,
}

impl RunningSubagent {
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
    /// such a row counts among the agents and can be clicked.
    fn is_live(self) -> bool {
        match self {
            Self::Queued | Self::Starting | Self::Working | Self::NeedsInput => true,
            Self::Idle | Self::Done | Self::Failed | Self::Stopped => false,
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

/// Pointer hit on the subagent rail: attach one run, follow a session the
/// followed session started, or open `/attach`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SubagentPointerTarget {
    Run(SubagentAttachTarget),
    Session(SessionId),
    OpenAttachPicker,
}

impl SubagentPointerTarget {
    pub(super) fn pointer_id(&self) -> &str {
        match self {
            Self::Run(target) => target.run_id.as_str(),
            Self::Session(session) => session.as_str(),
            Self::OpenAttachPicker => OPEN_ATTACH_PICKER_ID,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct SubagentPanel {
    rail: StackedRail<RunningSubagent>,
    /// The rows of the runs, then of the sessions, last shown.
    runs: Vec<RunningSubagent>,
    sessions: Vec<RunningSubagent>,
}

impl Default for SubagentPanel {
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

impl SubagentPanel {
    /// Shows `snapshots`, the runs, before the sessions it shows; returns
    /// whether the rows changed.
    pub(super) fn ingest(&mut self, snapshots: Vec<crate::tools::agent::SubagentSnapshot>) -> bool {
        self.runs = snapshots
            .into_iter()
            .map(|snapshot| RunningSubagent {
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
            .map(|started| RunningSubagent {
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

    /// Returns whether the hovered run changed.
    pub(super) fn set_hovered(&mut self, run_id: Option<&str>) -> bool {
        self.rail.set_hovered(run_id)
    }

    /// Returns whether the pressed run changed.
    pub(super) fn set_pressed(&mut self, run_id: Option<&str>) -> bool {
        self.rail.set_pressed(run_id)
    }

    pub(super) fn pressed_run_id(&self) -> Option<&str> {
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
    ) -> Option<SubagentPointerTarget> {
        match self.rail.hit_at(area, column, row)? {
            RailHit::Overflow => Some(SubagentPointerTarget::OpenAttachPicker),
            RailHit::Item(run_id) => self
                .rail
                .items()
                .iter()
                .find(|agent| agent.id == run_id)
                .map(|agent| match &agent.child {
                    RailChild::Run { agent_id, .. } => {
                        SubagentPointerTarget::Run(SubagentAttachTarget {
                            run_id: agent.id.clone(),
                            agent_id: agent_id.clone(),
                        })
                    }
                    RailChild::Session { session, .. } => {
                        SubagentPointerTarget::Session(session.clone())
                    }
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

impl RailItem for RunningSubagent {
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
    agent: &RunningSubagent,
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

fn rail_identity(agent: &RunningSubagent, row_style: ratatui::style::Style) -> Vec<Span<'static>> {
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

fn agent_activity(agent: &RunningSubagent) -> (String, ratatui::style::Style) {
    match agent.state {
        RailState::Queued => ("queued".into(), Theme::text()),
        RailState::Starting => ("starting".into(), Theme::text()),
        RailState::Working => (
            activity_label(agent.last_activity.as_deref()).to_owned(),
            Theme::text(),
        ),
        RailState::NeedsInput => ("needs input".into(), Theme::warning()),
        RailState::Idle => ("✓ idle".into(), Theme::activity_rail_success()),
        RailState::Done => ("✓ done".into(), Theme::activity_rail_success()),
        RailState::Failed => ("✗ error".into(), Theme::activity_rail_error()),
        RailState::Stopped => ("✗ stopped".into(), Theme::activity_rail_dim()),
    }
}

#[cfg(test)]
#[path = "subagent_panel_tests.rs"]
mod tests;
