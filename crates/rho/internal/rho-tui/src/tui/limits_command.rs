use crate::tui::daemon_failure::ask_on;
use std::{
    borrow::Cow,
    sync::{Arc, Weak},
    time::Instant,
};

use ratatui::{
    style::Style,
    text::{Line, Span},
};
use rho_protocol::{
    methods::LimitsRead, ErrorCode, LimitsFailure, LimitsOrigin, LimitsReadParams,
    LimitsReadResponse, LimitsScope, LimitsSection, LimitsSectionId, LimitsWindow,
};

use super::{
    activity::LoadingSpinner,
    background_tasks::{TaskId, UiOutput},
    daemon_failure::DaemonFailure,
    overlay_panel::{PanelBody, PanelState},
    panel_text::{heading_with_status, indented_wrapped_lines, truncate_to},
    render::display_width,
    theme::Theme,
    App, ComposerMode, PanelOverlay,
};
use rho_daemon_link::daemon_client::Link;
use rho_other_agents::claude_runtime::rate_limit::format_age_since;

const BAR_WIDTH: usize = 10;
const RELATIVE_RESET_CUTOFF_SECONDS: i64 = 24 * 60 * 60;
const TITLE: &str = "Usage limits";
const FOOTER: &str = "Enter/Esc close";
const DISCONNECTED: &str = "not connected to the rho daemon";
const UNAVAILABLE: &str = "could not read usage limits from the rho daemon";

pub(super) type LimitsFetchResult = Result<LimitsReadResponse, &'static str>;

fn read_error(error: DaemonFailure) -> &'static str {
    if !error.was_refused() {
        return DISCONNECTED;
    }
    match error.error_code() {
        Some(ErrorCode::MethodNotFound) => "update and restart the rho daemon to see usage limits",
        Some(ErrorCode::CapabilityRequired) => "this client cannot read usage limits",
        Some(ErrorCode::LocalOnly | ErrorCode::NotForLinkedMachines) => {
            "usage limits require a local daemon connection"
        }
        _ => UNAVAILABLE,
    }
}

/// A reopen joins the whole outstanding read, including rows that finished
/// while closed. Drop this view as soon as the last task settles.
pub(super) struct PendingLimits {
    link: Weak<Link>,
    view: Arc<LimitsView>,
}

#[derive(Clone, Debug)]
enum LimitsView {
    Loading,
    Error(&'static str),
    Rows(Vec<Row>),
}

#[derive(Clone, Debug)]
struct Row {
    section: LimitsSection,
    checking: bool,
}

impl Row {
    fn snapshot(section: LimitsSection) -> Self {
        let checking = section.refreshable
            && matches!(
                section.failure,
                None | Some(
                    LimitsFailure::Unavailable
                        | LimitsFailure::RateLimited
                        | LimitsFailure::SignedOut
                )
            )
            && matches!(
                section.sample.as_ref().map(|sample| sample.origin),
                None | Some(LimitsOrigin::Cached | LimitsOrigin::Live | LimitsOrigin::Observed)
            );
        Self { section, checking }
    }

    fn windows(&self) -> &[LimitsWindow] {
        self.section
            .sample
            .as_ref()
            .map_or(&[], |sample| sample.windows.as_slice())
    }
}

impl LimitsView {
    fn is_checking(&self) -> bool {
        match self {
            Self::Loading => true,
            Self::Rows(rows) => rows.iter().any(|row| row.checking),
            Self::Error(_) => false,
        }
    }

    fn finish_refresh(&mut self, id: &LimitsSectionId, result: LimitsFetchResult) {
        let Self::Rows(rows) = self else { return };
        let Some(index) = rows
            .iter()
            .position(|row| row.checking && row.section.id == *id)
        else {
            return;
        };
        let row = &mut rows[index];
        row.checking = false;
        match result {
            Ok(response) if response.sections.is_empty() => {
                rows.remove(index);
            }
            Ok(mut response) if response.sections.len() == 1 && response.sections[0].id == *id => {
                row.section = response.sections.remove(0);
            }
            // Do not interpret an unrelated response as removal or success.
            _ => row.section.failure = Some(LimitsFailure::Unavailable),
        }
    }
}

#[derive(Debug)]
pub(super) struct LimitsOverlay {
    view: Arc<LimitsView>,
    panel: PanelState,
    checking_started: Instant,
}

impl PanelBody for LimitsOverlay {
    fn state(&self) -> &PanelState {
        &self.panel
    }

    fn state_mut(&mut self) -> &mut PanelState {
        &mut self.panel
    }

    fn title(&self) -> &str {
        TITLE
    }

    fn footer(&self, _width: usize) -> Cow<'_, str> {
        FOOTER.into()
    }

    fn body_lines(&self, width: usize, now: Instant) -> Vec<Line<'static>> {
        let spinner = self
            .is_checking()
            .then(|| LoadingSpinner::frame_since(self.checking_started, now));
        overlay_body_lines(&self.view, width, spinner, chrono::Utc::now().timestamp())
    }
}

impl LimitsOverlay {
    pub(super) fn is_checking(&self) -> bool {
        self.view.is_checking()
    }
}

fn limits_task(id: &TaskId) -> bool {
    matches!(id, TaskId::UsageLimits(_))
}

impl App {
    pub(super) fn execute_limits_command(
        &mut self,
        terminal: &mut crate::tui::DefaultTerminal,
    ) -> anyhow::Result<()> {
        self.start_limits_command();
        self.paint(terminal)?;
        Ok(())
    }

    pub(super) fn start_limits_command(&mut self) {
        let link = self.info.session.daemon.settings_link();
        let view = match (&self.pending_limits, link) {
            (Some(pending), Some(link)) if pending.link.ptr_eq(&Arc::downgrade(&link)) => {
                pending.view.clone()
            }
            (_, link) => {
                // abort also removes completed outputs not yet dispatched.
                self.tasks.abort(limits_task);
                self.pending_limits = link.map(|link| {
                    let params = LimitsReadParams::snapshot(LimitsScope::Models);
                    self.spawn_limits_fetch(&link, params);
                    PendingLimits {
                        link: Arc::downgrade(&link),
                        view: Arc::new(LimitsView::Loading),
                    }
                });
                self.pending_limits.as_ref().map_or_else(
                    || Arc::new(LimitsView::Error(DISCONNECTED)),
                    |pending| pending.view.clone(),
                )
            }
        };
        let overlay = LimitsOverlay {
            view,
            panel: PanelState::default(),
            checking_started: Instant::now(),
        };
        self.input_ui
            .set_composer(ComposerMode::Panel(PanelOverlay::Limits(overlay)));
        self.set_status("usage limits");
    }

    pub(super) async fn cancel_limits_command(&mut self) {
        self.pending_limits = None;
        if let ComposerMode::Panel(PanelOverlay::Limits(overlay)) = self.input_ui.composer_mut() {
            overlay.view = Arc::new(LimitsView::Error(
                "credentials changed; reopen usage limits",
            ));
            overlay.panel.pointer.clear_selection();
        }
        self.tasks.cancel(limits_task).await;
    }

    fn spawn_limits_fetch(&mut self, link: &Arc<Link>, params: LimitsReadParams) {
        let link = link.clone();
        let id = params.refresh.clone();
        self.tasks.spawn(
            TaskId::UsageLimits(id.clone()),
            async move {
                ask_on::<LimitsRead>(&link, &params)
                    .await
                    .map_err(read_error)
            },
            move |result| UiOutput::UsageLimits(id, result.unwrap_or(Err(UNAVAILABLE))).into(),
        );
    }

    pub(super) fn apply_limits_fetch(
        &mut self,
        id: Option<LimitsSectionId>,
        result: LimitsFetchResult,
    ) -> bool {
        let Some(mut pending) = self.pending_limits.take() else {
            return false;
        };
        let current = self
            .info
            .session
            .daemon
            .settings_link()
            .filter(|link| pending.link.ptr_eq(&Arc::downgrade(link)));
        if let Some(link) = current {
            if let Some(id) = id {
                Arc::make_mut(&mut pending.view).finish_refresh(&id, result);
            } else {
                // Closing before the passive snapshot arrived withdraws the
                // request to start probes. Already-started rows can finish.
                if !matches!(
                    self.input_ui.composer(),
                    ComposerMode::Panel(PanelOverlay::Limits(_))
                ) {
                    return false;
                }
                pending.view = Arc::new(match result {
                    Ok(response) => {
                        let mut seen = std::collections::HashSet::new();
                        let rows: Vec<_> = response
                            .sections
                            .into_iter()
                            .filter(|section| seen.insert(section.id.clone()))
                            .map(Row::snapshot)
                            .collect();
                        for row in rows.iter().filter(|row| row.checking) {
                            let params = LimitsReadParams::refresh(
                                LimitsScope::Models,
                                row.section.id.clone(),
                            );
                            self.spawn_limits_fetch(&link, params);
                        }
                        LimitsView::Rows(rows)
                    }
                    Err(message) => LimitsView::Error(message),
                });
            }
        } else {
            self.tasks.abort(limits_task);
            pending.view = Arc::new(LimitsView::Error(DISCONNECTED));
        }
        let view = pending.view.clone();
        if view.is_checking() {
            self.pending_limits = Some(pending);
        }
        let ComposerMode::Panel(PanelOverlay::Limits(overlay)) = self.input_ui.composer_mut()
        else {
            return false;
        };
        overlay.view = view;
        overlay.panel.pointer.clear_selection();
        true
    }
}

fn empty_note() -> String {
    "no supported providers are connected and no Claude Code limits are known yet; connect Codex with /login openai-codex, Kimi Code with /login kimi-code, SpaceXSI with /login xai-oauth, OpenCode Go with /login opencode-go, sign in with /login claude-code, or install agy 1.5.22 or later for Antigravity"
        .into()
}

fn overlay_body_lines(
    view: &LimitsView,
    width: usize,
    spinner: Option<&str>,
    now_unix: i64,
) -> Vec<Line<'static>> {
    let rows = match view {
        LimitsView::Loading => {
            return vec![Line::from(format!("  {} checking", spinner.unwrap_or("⠙")))];
        }
        LimitsView::Error(note) => return indented_wrapped_lines(note, 2, width, Theme::dim()),
        LimitsView::Rows(rows) if rows.is_empty() => {
            return indented_wrapped_lines(&empty_note(), 2, width, Theme::dim());
        }
        LimitsView::Rows(rows) => rows,
    };
    let mut lines = Vec::new();
    let label_width = rows
        .iter()
        .flat_map(Row::windows)
        .map(|window| display_width(&window.label))
        .max()
        .unwrap_or(0)
        .max(display_width("Usage"));

    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            lines.push(Line::default());
        }
        lines.push(heading_with_status(
            &row.section.label,
            &heading_status(row, spinner, now_unix),
            width,
        ));
        if row.windows().is_empty() {
            if row.checking {
                lines.push(placeholder_window_line(label_width, width));
            } else if row.section.failure.is_none()
                && row
                    .section
                    .sample
                    .as_ref()
                    .is_some_and(|sample| !sample.partial)
            {
                lines.push(Line::from(Span::styled(
                    "  no active usage limit windows reported",
                    Theme::dim(),
                )));
            }
        }
        lines.extend(row.windows().iter().flat_map(|window| {
            usage_limit_window_lines(window, label_width, width, now_unix, Theme::text())
        }));
    }
    lines
}

fn heading_status(row: &Row, spinner: Option<&str>, now: i64) -> String {
    let section = &row.section;
    let sample = section.sample.as_ref();
    let mut parts = Vec::new();
    if row.checking {
        let verb = if sample.is_some() {
            "updating"
        } else {
            "checking"
        };
        parts.push(format!("{} {verb}", spinner.unwrap_or("⠙")));
    } else if let Some(failure) = section.failure.filter(|failure| {
        *failure != LimitsFailure::Unavailable
            || !sample.is_some_and(|s| s.origin == LimitsOrigin::Observed)
    }) {
        parts.push(
            match (failure, sample) {
                (LimitsFailure::SignedOut, _) => "signed out",
                (LimitsFailure::RateLimited, Some(_)) => "rate limited · showing last known",
                (LimitsFailure::RateLimited, None) => "rate limited · try again in a moment",
                (_, Some(_)) => "update failed",
                (_, None) => "unavailable",
            }
            .into(),
        );
    } else if sample.is_none() {
        parts.push("not checked".into());
    }
    if let Some(sample) = sample {
        if sample.partial {
            parts.push("partial".into());
        }
        let age = format_age_since(sample.at_unix, now);
        match sample.origin {
            LimitsOrigin::Live if parts.is_empty() => {}
            LimitsOrigin::Live | LimitsOrigin::Cached => {
                parts.push(age.unwrap_or_else(|| "last known".into()));
            }
            LimitsOrigin::Observed => {
                parts
                    .push(age.map_or_else(|| "last seen".into(), |age| format!("last seen {age}")));
            }
            _ => parts.push("unknown source".into()),
        }
    }
    parts.join(" · ")
}

fn placeholder_window_line(label_width: usize, width: usize) -> Line<'static> {
    let prefix = format!("  {:label_width$}   ", "—");
    let bar = "░".repeat(BAR_WIDTH);
    let text = format!("{prefix}{bar}");
    Line::from(Span::styled(truncate_to(&text, width), Theme::dim()))
}

fn usage_limit_window_lines(
    window: &LimitsWindow,
    label_width: usize,
    width: usize,
    now: i64,
    block_style: Style,
) -> Vec<Line<'static>> {
    let reset = window
        .resets_at_unix
        .map(|resets_at| format!("resets {}", format_reset_at(resets_at, now)));
    let observed = window
        .observed_at_unix
        .and_then(|at| format_age_since(at, now));
    let note = match (&window.note, observed) {
        (Some(note), Some(age)) => Some(format!("{note}, observed {age}")),
        (None, Some(age)) => Some(format!("observed {age}")),
        (note, None) => note.clone(),
    };
    let note = note.as_deref();

    if let Some(remaining) = window.remaining_percent {
        return remaining_window_lines(
            &window.label,
            label_width,
            remaining.round().clamp(0.0, 100.0) as u8,
            reset.as_deref(),
            note,
            width,
            block_style,
        );
    }

    let mut detail = String::new();
    if let Some(note) = note {
        detail.push_str(note);
    }
    if let Some(reset) = &reset {
        if !detail.is_empty() {
            detail.push_str("  · ");
        }
        detail.push_str(reset);
    }
    let text = if detail.is_empty() {
        format!("  {:label_width$}", window.label)
    } else {
        format!("  {:label_width$}   {detail}", window.label)
    };
    vec![Line::from(Span::styled(
        truncate_to(&text, width),
        block_style,
    ))]
}

fn remaining_window_lines(
    label: &str,
    label_width: usize,
    remaining: u8,
    reset: Option<&str>,
    note: Option<&str>,
    width: usize,
    block_style: Style,
) -> Vec<Line<'static>> {
    let filled = (usize::from(remaining) * BAR_WIDTH + 50) / 100;
    let bar_style = block_style.patch(remaining_style(remaining));
    let prefix = format!("  {label:label_width$}   ");
    let percent = format!("  {remaining}% left");
    let mut suffix = String::new();
    if let Some(reset) = reset {
        suffix.push_str("  · ");
        suffix.push_str(reset);
    }
    if let Some(note) = note {
        suffix.push_str("  · ");
        suffix.push_str(note);
    }
    let show_suffix =
        display_width(&prefix) + BAR_WIDTH + display_width(&percent) + display_width(&suffix)
            <= width;
    let main_line = Line::from(vec![
        Span::styled(prefix, block_style),
        Span::styled("█".repeat(filled), bar_style),
        Span::styled(
            "░".repeat(BAR_WIDTH - filled),
            block_style.patch(Theme::dim()),
        ),
        Span::styled(percent, block_style),
        Span::styled(
            if show_suffix {
                suffix.clone()
            } else {
                String::new()
            },
            block_style,
        ),
    ]);
    if show_suffix {
        return vec![main_line];
    }
    let mut lines = vec![main_line];
    if let Some(reset) = reset {
        lines.push(Line::from(Span::styled(
            format!("  {reset}"),
            block_style.patch(Theme::dim()),
        )));
    }
    if let Some(note) = note {
        lines.extend(indented_wrapped_lines(
            note,
            2,
            width,
            block_style.patch(Theme::dim()),
        ));
    }
    lines
}

fn remaining_style(remaining: u8) -> Style {
    if remaining > 50 {
        Theme::success()
    } else if remaining >= 20 {
        Theme::warning()
    } else {
        Theme::error()
    }
}

fn format_reset_at(resets_at_unix: i64, now: i64) -> String {
    let seconds = resets_at_unix.saturating_sub(now);
    if seconds <= 0 {
        return "now".into();
    }
    if seconds < RELATIVE_RESET_CUTOFF_SECONDS {
        let hours = seconds / 3600;
        let minutes = seconds % 3600 / 60;
        return if hours > 0 {
            format!("in {hours}h {minutes}m")
        } else {
            format!("in {minutes}m")
        };
    }

    chrono::DateTime::from_timestamp(resets_at_unix, 0)
        .map(|reset| {
            reset
                .with_timezone(&chrono::Local)
                .format("%b %d at %-I:%M %p")
                .to_string()
        })
        .unwrap_or_else(|| format!("at Unix time {resets_at_unix}"))
}

#[cfg(test)]
#[path = "limits_command_tests.rs"]
mod tests;
