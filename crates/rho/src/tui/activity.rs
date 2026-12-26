use std::time::{Duration, Instant};

use ratatui::{
    style::Style,
    text::{Line, Span},
};
use rho_protocol::RetryReason;
use rho_sdk::{ProviderErrorKind, ProviderStreamResetReason};

use super::{
    render::{display_width, truncate_one_line},
    running_calls::RunningCalls,
    theme::Theme,
};
use crate::presentation::{compaction::compaction_call_id, view_model_event::ViewModelEvent};
use crate::title::{THINKING, WRITING};

/// Rows occupied by the spinner/jump activity rail.
pub(super) const ACTIVITY_RAIL_ROWS: usize = 1;
/// Blank breathing room kept above the rail while bottom-following.
pub(super) const ACTIVITY_CONTENT_GAP_ROWS: usize = 1;

/// Tree connector for stacked activity-rail rows.
pub(super) fn tree_connector(is_last: bool) -> &'static str {
    if is_last {
        "  └ "
    } else {
        "  ├ "
    }
}

/// Visible stacked rows shared by the agent and process rails.
pub(super) const MAX_VISIBLE_RAIL_ROWS: usize = 2;

/// Agent-row identity prefix (glyph + space).
pub(super) const AGENT_GLYPH: &str = "◉ ";
/// Process-row identity prefix (glyph + space).
pub(super) const PROCESS_GLYPH: &str = "⚙ ";

/// How an activity-rail row is being pointed at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum RailRowState {
    #[default]
    Idle,
    Hovered,
    Pressed,
}

/// One stacked activity-rail row. Identity styling stays at the call site.
pub(super) struct RailRow {
    pub(super) connector: &'static str,
    pub(super) identity: Vec<Span<'static>>,
    pub(super) activity: String,
    pub(super) activity_style: Style,
    pub(super) trailing: String,
    pub(super) trailing_style: Style,
    pub(super) row_style: Style,
}

impl RailRow {
    pub(super) fn into_line(self, width: usize) -> Line<'static> {
        const SEPARATOR: &str = "  ·  ";
        const MIN_GAP: usize = 2;

        let content_width = width.saturating_sub(display_width(self.connector));
        let row_style = self.row_style;
        let identity_style = self.identity_style();
        let mut spans = Vec::with_capacity(self.identity.len() + 5);
        spans.push(Span::styled(self.connector, Theme::dim().patch(row_style)));

        let trailing_reserve = if self.trailing.is_empty() {
            0
        } else {
            (MIN_GAP + display_width(&self.trailing)).min(content_width)
        };
        let identity_plain: String = self
            .identity
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        let identity_width = display_width(&identity_plain);
        let identity_budget = content_width.saturating_sub(trailing_reserve);
        let mut used = if identity_width <= identity_budget {
            spans.extend(self.identity);
            identity_width
        } else {
            let identity = truncate_one_line(&identity_plain, identity_budget);
            let shown = display_width(&identity);
            if shown > 0 {
                spans.push(Span::styled(identity, identity_style.patch(row_style)));
            }
            shown
        };

        let separator_width = display_width(SEPARATOR);
        let activity_budget =
            content_width.saturating_sub(used + trailing_reserve + separator_width);
        // Skip the middle column unless it can show more than a lone ellipsis.
        if !self.activity.is_empty() && activity_budget > 1 {
            let activity = truncate_one_line(&self.activity, activity_budget);
            if !activity.is_empty() {
                used += separator_width + display_width(&activity);
                spans.push(Span::styled(SEPARATOR, Theme::dim().patch(row_style)));
                spans.push(Span::styled(activity, row_style.patch(self.activity_style)));
            }
        }

        if !self.trailing.is_empty() {
            let remaining = content_width.saturating_sub(used);
            let gap = if remaining > MIN_GAP { MIN_GAP } else { 0 };
            let trailing_budget = remaining.saturating_sub(gap);
            if trailing_budget > 0 {
                let trailing = truncate_one_line(&self.trailing, trailing_budget);
                used += gap + display_width(&trailing);
                if gap > 0 {
                    spans.push(Span::styled(" ".repeat(gap), row_style));
                }
                spans.push(Span::styled(trailing, row_style.patch(self.trailing_style)));
            }
        }

        let fill = content_width.saturating_sub(used);
        if fill > 0 {
            spans.push(Span::styled(" ".repeat(fill), row_style));
        }
        Line::from(spans)
    }

    fn identity_style(&self) -> Style {
        self.identity
            .first()
            .map(|span| span.style)
            .unwrap_or_else(Theme::dim)
    }
}

/// Hidden-row copy for a per-panel overflow summary.
pub(super) fn overflow_label(hidden: usize, singular: &str, plural: &str) -> String {
    if hidden == 1 {
        format!("1 more {singular}")
    } else {
        format!("{hidden} more {plural}")
    }
}

/// Indices to paint when a panel has more rows than `height` / the shared cap.
///
/// Live rows win over finished rows. Finished failures win over finished
/// successes. Original order is preserved among the rows that remain. When
/// anything is hidden, the last visible slot is reserved for a summary.
pub(super) fn select_capped_rail_rows<T>(
    rows: &[T],
    height: usize,
    is_live: impl Fn(&T) -> bool,
    is_failure: impl Fn(&T) -> bool,
) -> (Vec<usize>, Option<usize>) {
    let cap = MAX_VISIBLE_RAIL_ROWS.min(height);
    if cap == 0 || rows.is_empty() {
        return (Vec::new(), None);
    }
    if rows.len() <= cap {
        return ((0..rows.len()).collect(), None);
    }
    let content_slots = cap.saturating_sub(1);
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by_key(|&index| {
        let rank = if is_live(&rows[index]) {
            0_u8
        } else if is_failure(&rows[index]) {
            1
        } else {
            2
        };
        (rank, index)
    });
    order.truncate(content_slots);
    order.sort_unstable();
    let hidden = rows.len() - order.len();
    (order, Some(hidden))
}

/// Transcript rows reserved under the history panel while bottom-following with
/// activity chrome. Manual scroll keeps the full panel so content can sit under
/// the overlay.
pub(super) fn bottom_follow_activity_inset(activity_active: bool, bottom_follow: bool) -> usize {
    if activity_active && bottom_follow {
        ACTIVITY_RAIL_ROWS + ACTIVITY_CONTENT_GAP_ROWS
    } else {
        0
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ActivityPhase {
    #[default]
    Starting,
    WaitingForProvider,
    Thinking,
    Responding,
    PreparingTool,
    RunningTool,
    RetryingProvider,
    LoadingToolSources,
    Compacting,
    HandingOff,
    WaitingForApproval,
    WaitingForInput,
    /// The turn waits in line for a slot of the agent budget.
    Queued,
}

impl ActivityPhase {
    /// The phase `event` puts the turn in, or `None` when it stays in its own.
    pub(super) fn after(event: &ViewModelEvent) -> Option<Self> {
        match event {
            ViewModelEvent::RunStarted => Some(Self::Starting),
            // Compaction is tool-shaped; keep the dedicated activity phase via call id.
            ViewModelEvent::ToolFinished { call_id, .. } if call_id == &compaction_call_id() => {
                Some(Self::Starting)
            }
            ViewModelEvent::ToolFinished { .. } => None,
            ViewModelEvent::StepStarted(_) => Some(Self::WaitingForProvider),
            ViewModelEvent::ToolStarted { call_id, .. } if call_id == &compaction_call_id() => {
                Some(Self::Compacting)
            }
            ViewModelEvent::ToolStarted { .. }
            | ViewModelEvent::ToolUpdated { .. }
            | ViewModelEvent::ToolDetached { .. } => Some(Self::RunningTool),
            ViewModelEvent::ToolCallUpdated { .. } | ViewModelEvent::ToolCallProposed { .. } => {
                Some(Self::PreparingTool)
            }
            ViewModelEvent::ProviderStreamReset(_) | ViewModelEvent::ProviderRetry => {
                Some(Self::RetryingProvider)
            }
            ViewModelEvent::OutputDelta(_) => Some(Self::Responding),
            ViewModelEvent::ReasoningDelta(_) => Some(Self::Thinking),
            ViewModelEvent::LiveOutputText(_)
            | ViewModelEvent::SteeringApplied(_)
            | ViewModelEvent::SteeringDelivered(_)
            | ViewModelEvent::ContextUsage(_)
            | ViewModelEvent::Usage(_)
            | ViewModelEvent::ModelCallCompleted(_) => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::WaitingForProvider => "waiting for provider",
            Self::Thinking => THINKING,
            Self::Responding => WRITING,
            Self::PreparingTool => "preparing tool",
            // The line names the calls that run instead ([`RunningCalls`]).
            Self::RunningTool => "using a tool",
            Self::RetryingProvider => "retrying provider",
            Self::LoadingToolSources => "loading external tools",
            Self::Compacting => "compacting context",
            Self::HandingOff => "handing off",
            Self::WaitingForApproval => "waiting for approval",
            Self::WaitingForInput => "waiting for input",
            Self::Queued => "queued",
        }
    }
}

/// Structured provider-retry context for spinner/status copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ProviderRetryHint {
    pub(super) reason: ProviderStreamResetReason,
    /// How long the turn waits before it asks again, when the daemon said.
    /// The wait in `reason` is only what the provider asked for.
    pub(super) wait: Option<Duration>,
}

impl ProviderRetryHint {
    /// The hint for a retry for `reason`, which reads as the SDK reason it
    /// came from. `None` when the provider only sends a failed request
    /// again, which shows without a hint.
    pub(super) fn of(reason: RetryReason, retry_after_ms: Option<u64>) -> Option<Self> {
        let reason = match reason {
            RetryReason::RateLimit => ProviderStreamResetReason::RetryableFailure {
                kind: ProviderErrorKind::RateLimit,
                retry_after: None,
            },
            RetryReason::ProviderError => ProviderStreamResetReason::RetryableFailure {
                kind: ProviderErrorKind::Other,
                retry_after: None,
            },
            RetryReason::InvalidResponse => ProviderStreamResetReason::InvalidResponse,
            RetryReason::ContextOverflow => ProviderStreamResetReason::ContextOverflow,
            RetryReason::RequestFailed => return None,
            // `Unknown`, or a reason a newer daemon sends: it retries, for a
            // reason this TUI cannot say.
            _ => return None,
        };
        Some(Self {
            reason,
            wait: retry_after_ms.map(Duration::from_millis),
        })
    }

    /// The activity rail's text with `left` of the wait to go, in whole
    /// seconds rounded up so the count ends at `1s`.
    fn countdown_label(self, left: Duration) -> String {
        let seconds = left.as_secs() + u64::from(left.subsec_nanos() > 0);
        let retrying = format!(
            "retrying in {}",
            crate::subagent::format_elapsed_secs(seconds)
        );
        match self.reason {
            ProviderStreamResetReason::RetryableFailure {
                kind: ProviderErrorKind::RateLimit,
                ..
            } => format!("rate limited · {retrying}"),
            _ => retrying,
        }
    }

    /// The status line's text, which stands still, so it leaves out how
    /// long the wait is.
    pub(super) fn status_label(self) -> String {
        match self.reason {
            ProviderStreamResetReason::RetryableFailure {
                kind: ProviderErrorKind::RateLimit,
                ..
            } => "rate limited · retrying".into(),
            // Compaction events follow a context overflow at once and own
            // the status line. The wildcard is required while the SDK enum
            // stays `#[non_exhaustive]`.
            _ => "retrying provider response".into(),
        }
    }
}

/// The agents under way, by what they do, as their rows say it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct AgentCounts {
    /// Waiting on a person's answer.
    pub(super) needs_input: usize,
    pub(super) working: usize,
    /// Waiting on another session's answer.
    pub(super) asks_session: usize,
    /// Waiting for a slot.
    pub(super) queued: usize,
}

impl AgentCounts {
    pub(super) fn total(self) -> usize {
        let Self {
            needs_input,
            working,
            asks_session,
            queued,
        } = self;
        needs_input + working + asks_session + queued
    }

    /// Whether no agent waits, as when there are none.
    fn all_working(self) -> bool {
        self.working == self.total()
    }

    /// How many need a person's answer, if any do.
    fn asking(self) -> Option<String> {
        (self.needs_input > 0).then(|| counted_noun(self.needs_input, "needs input", "need input"))
    }

    /// The agents by what they do, those that need an answer first; `None`
    /// while all of them work.
    fn by_state(self) -> Option<String> {
        if self.all_working() {
            return None;
        }
        let mut parts: Vec<_> = self.asking().into_iter().collect();
        if self.working > 0 {
            let agents = counted_noun(self.working, "agent", "agents");
            parts.push(format!("{agents} working"));
        }
        if self.asks_session > 0 {
            parts.push(counted_noun(
                self.asks_session,
                "asks a session",
                "ask a session",
            ));
        }
        if self.queued > 0 {
            parts.push(if parts.is_empty() {
                format!("{} queued", counted_noun(self.queued, "agent", "agents"))
            } else {
                format!("{} queued", self.queued)
            });
        }
        Some(parts.join(" · "))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct BackgroundCounts {
    pub(super) agents: AgentCounts,
    pub(super) process_count: usize,
    pub(super) workflow_count: usize,
}

impl BackgroundCounts {
    fn is_empty(self) -> bool {
        self.agents.total() == 0 && self.process_count == 0 && self.workflow_count == 0
    }

    fn nonzero(self) -> impl Iterator<Item = usize> {
        [self.agents.total(), self.process_count, self.workflow_count]
            .into_iter()
            .filter(|count| *count > 0)
    }

    fn compact(self) -> String {
        self.nonzero()
            .map(|count| count.to_string())
            .collect::<Vec<_>>()
            .join("+")
    }
}

/// The retry a turn waits for, as of one paint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PendingRetry {
    pub(super) hint: ProviderRetryHint,
    /// How much of the wait is left; `None` once it is over, or when no one
    /// said how long it is.
    pub(super) left: Option<Duration>,
}

impl PendingRetry {
    fn label(self) -> String {
        match self.left {
            Some(left) => self.hint.countdown_label(left),
            None => self.hint.status_label(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ActivityStatus {
    Parent {
        phase: ActivityPhase,
        retry: Option<PendingRetry>,
        /// The calls under way while [`ActivityPhase::RunningTool`].
        calls: RunningCalls,
        background: BackgroundCounts,
    },
    Background(BackgroundCounts),
    /// Nothing is running, but the rail still shows finished, undelivered
    /// rows, for as long as nothing gives the model their results: its line
    /// stays blank.
    FinishedRowsOnly,
}

impl ActivityStatus {
    pub(super) fn from_parent_and_background(
        parent: Option<(ActivityPhase, Option<PendingRetry>, RunningCalls)>,
        background: BackgroundCounts,
        rail_occupied: bool,
    ) -> Option<Self> {
        match (parent, background.is_empty(), rail_occupied) {
            (Some((phase, retry, calls)), _, _) => Some(Self::Parent {
                phase,
                retry,
                calls,
                background,
            }),
            (None, false, _) => Some(Self::Background(background)),
            (None, true, true) => Some(Self::FinishedRowsOnly),
            (None, true, false) => None,
        }
    }

    /// Whether its line counts work that runs in the background.
    fn counts_background(self) -> bool {
        match self {
            Self::Parent { background, .. } | Self::Background(background) => {
                !background.is_empty()
            }
            Self::FinishedRowsOnly => false,
        }
    }
}

fn phase_label(phase: ActivityPhase, retry: Option<PendingRetry>, calls: RunningCalls) -> String {
    match (phase, retry) {
        (ActivityPhase::RetryingProvider, Some(retry)) => retry.label(),
        (ActivityPhase::RunningTool, _) => calls.label(),
        _ => phase.label().to_string(),
    }
}

fn counted_noun(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural}")
    }
}

fn activity_status_labels(status: ActivityStatus) -> Vec<String> {
    let spinner = LoadingSpinner::FRAMES[0];
    match status {
        ActivityStatus::Parent {
            phase,
            retry,
            calls,
            background,
        } => parent_background_rungs(spinner, &phase_label(phase, retry, calls), background),
        ActivityStatus::Background(background) => background_only_rungs(spinner, background),
        ActivityStatus::FinishedRowsOnly => vec![String::new()],
    }
}

fn parent_background_rungs(spinner: &str, label: &str, counts: BackgroundCounts) -> Vec<String> {
    if counts.is_empty() {
        return vec![format!("{spinner} {label}"), spinner.into()];
    }
    let wide = background_wide(counts);
    let short = background_short(counts);
    vec![
        format!("{spinner} {label}  ·  {wide}"),
        format!("{spinner} {label} · {short}"),
        format!("{spinner} {short}"),
        spinner.into(),
    ]
}

/// The counts where `background_wide` does not fit: who needs an answer
/// outlasts every other count.
fn background_short(counts: BackgroundCounts) -> String {
    counts.agents.asking().unwrap_or_else(|| counts.compact())
}

fn background_only_rungs(spinner: &str, counts: BackgroundCounts) -> Vec<String> {
    let wide = background_wide(counts);
    let mut rungs = Vec::new();
    // Agents that do not all work already say what each does.
    if counts.nonzero().count() == 1 && counts.agents.all_working() {
        let verb = if counts.agents.working > 0 {
            "working"
        } else {
            "running"
        };
        rungs.push(format!("{spinner} {wide} {verb}"));
    }
    rungs.extend([
        format!("{spinner} {wide}"),
        format!("{spinner} {}", background_short(counts)),
        spinner.into(),
    ]);
    rungs.dedup();
    rungs
}

fn background_wide(counts: BackgroundCounts) -> String {
    let counted =
        |count: usize, singular, plural| (count > 0).then(|| counted_noun(count, singular, plural));
    [
        counts
            .agents
            .by_state()
            .or_else(|| counted(counts.agents.total(), "agent", "agents")),
        counted(counts.process_count, "process", "processes"),
        counted(counts.workflow_count, "workflow", "workflows"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

/// Status ladder first, then a trailing timer on the widest label while a
/// turn runs, whose clock `elapsed` is: a queued turn does not run, and
/// background work started at times of its own, which its rows show.
///
/// Narrow widths drop `hint`, the key that lists the background work and
/// `None` when it has none, then
/// the timer before degrading the status text, matching stacked rails that
/// keep elapsed as a trailing column.
fn activity_label(
    available: usize,
    status: ActivityStatus,
    elapsed: Option<Duration>,
    hint: Option<&str>,
) -> String {
    let first_frame = LoadingSpinner::FRAMES[0];
    let labels = activity_status_labels(status);
    let mut candidates = Vec::with_capacity(labels.len() + 2);
    let runs = match status {
        ActivityStatus::Parent { phase, .. } => phase != ActivityPhase::Queued,
        ActivityStatus::Background(_) | ActivityStatus::FinishedRowsOnly => false,
    };
    if let Some(elapsed) = elapsed.filter(|_| runs) {
        candidates.push(format!(
            "{} · {}",
            labels[0],
            super::elapsed::format_elapsed(elapsed)
        ));
    }
    candidates.extend(labels);
    if let Some(hint) = hint.filter(|_| status.counts_background()) {
        candidates.insert(0, format!("{} · {hint}", candidates[0]));
    }
    candidates
        .into_iter()
        .find(|label| display_width(label) <= available)
        .unwrap_or_else(|| first_frame.chars().take(available).collect())
}

#[derive(Clone, Debug, Default)]
pub(super) struct LoadingSpinner {
    started_at: Option<Instant>,
}

impl LoadingSpinner {
    const FRAMES: [&'static str; 8] = ["⠙", "⠋", "⠇", "⡆", "⣄", "⣠", "⢰", "⠸"];
    pub(super) const FRAME_INTERVAL: Duration = Duration::from_millis(95);

    pub(super) fn start(&mut self) {
        self.start_at(Instant::now());
    }

    pub(super) fn start_at(&mut self, started_at: Instant) {
        self.started_at = Some(started_at);
    }

    pub(super) fn start_if_needed(&mut self) {
        if self.started_at.is_none() {
            self.start();
        }
    }

    pub(super) fn stop(&mut self) {
        self.started_at = None;
    }

    pub(super) fn frame_since(started_at: Instant, now: Instant) -> &'static str {
        let interval_ms = Self::FRAME_INTERVAL.as_millis().max(1);
        let frame = now
            .saturating_duration_since(started_at)
            .as_millis()
            .checked_div(interval_ms)
            .unwrap_or(0) as usize;
        Self::FRAMES[frame % Self::FRAMES.len()]
    }

    fn frame_at(&self, now: Instant) -> &'static str {
        let Some(started_at) = self.started_at else {
            return Self::FRAMES[0];
        };
        Self::frame_since(started_at, now)
    }

    pub(super) fn elapsed_at(&self, now: Instant) -> Option<Duration> {
        self.started_at
            .map(|started_at| now.saturating_duration_since(started_at))
    }

    pub(super) fn line(
        &self,
        now: Instant,
        available: usize,
        status: ActivityStatus,
        background_hint: Option<&str>,
    ) -> Line<'static> {
        let label = activity_label(available, status, self.elapsed_at(now), background_hint);
        let Some(rest) = label.strip_prefix(Self::FRAMES[0]) else {
            return Line::default();
        };
        Line::from(vec![
            Span::styled(self.frame_at(now), Theme::accent()),
            Span::styled(rest.to_string(), Theme::activity_rail_dim()),
        ])
    }
}

/// What the jump-to-bottom chip should communicate beyond navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum JumpChipState {
    /// Plain navigation affordance while reading history.
    Neutral,
    /// The last provider turn finished while the user was scrolled away.
    ResponseReady,
    /// An approval prompt is blocking the agent.
    ApprovalNeeded,
    /// A questionnaire or input form is blocking the agent.
    InputNeeded,
}

impl JumpChipState {
    pub(super) fn is_attention(self) -> bool {
        self != Self::Neutral
    }

    /// (full label, compact label) used by [`jump_to_bottom_text`].
    fn labels(self) -> (&'static str, &'static str) {
        match self {
            Self::Neutral => ("jump to bottom", "bottom"),
            Self::ResponseReady => ("response ready", "ready"),
            Self::ApprovalNeeded => ("approval needed", "ask"),
            Self::InputNeeded => ("input needed", "input"),
        }
    }
}

/// Names `binding`, the key that does it, when one does.
pub(super) fn jump_to_bottom_text(
    width: usize,
    binding: Option<&str>,
    alongside_activity: bool,
    state: JumpChipState,
) -> String {
    let (full_action, compact_action) = state.labels();
    let (full, compact, shortcut) = match binding {
        Some(binding) => (
            format!("↓ {full_action}  {binding}"),
            format!("↓ {compact_action} {binding}"),
            format!("↓ {binding}"),
        ),
        None => (
            format!("↓ {full_action}"),
            format!("↓ {compact_action}"),
            "↓".to_owned(),
        ),
    };
    // Compact activity after the timer has already dropped. The live label
    // degrades elapsed first, so the jump chip only needs this floor.
    let activity_width = usize::from(alongside_activity)
        * (display_width(LoadingSpinner::FRAMES[0]) + display_width(" 0") + 1);
    let available = width.saturating_sub(activity_width);

    if display_width(&full) <= available {
        full
    } else if display_width(&compact) <= available {
        compact
    } else if display_width(&shortcut) <= width {
        shortcut
    } else {
        truncate_one_line(&shortcut, width)
    }
}

#[cfg(test)]
#[path = "activity_tests.rs"]
mod tests;
