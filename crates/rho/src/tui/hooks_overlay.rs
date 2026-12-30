//! `/hooks` overlay: the resolved spawn contract in the single-pane popup.
//!
//! Trusting a workspace means trusting the programs listed here, so every
//! field that decides what runs is on screen: files, the untrusted-file
//! notice, argv, working directory, timeout, and environment. Field values
//! share a column, and each argv element stays one token, so a wrapped path
//! cannot be read as another argument. A hook that failed also shows its
//! latest failure. The top row says whether projects' hooks are trusted, and
//! `t` changes it (`hooks_trust.rs`).

use std::{borrow::Cow, time::Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    style::Style,
    text::{Line, Span},
};

use super::{
    composer_chrome::join_footer_parts,
    hooks_trust::{self, HooksTrust},
    overlay_panel::{PanelBody, PanelKeyOutcome, PanelScroll, PanelState},
    panel_text::{heading_with_status, indented_wrapped_lines, truncate_to},
    render::{display_width, wrap_line_at_whitespace},
    theme::Theme,
    App, ComposerMode, PanelOverlay,
};
use rho_sessions::hooks::{
    HookActivityView, HookContractView, HookListedStatus, HookReport, InvalidHooksFileView,
};

const TITLE: &str = "Hooks";
const FOOTER: &str = "Enter/Esc close";
const TRUST_KEY: char = 't';
const NO_FILES: &str = "no hooks files found";
const NO_HOOKS: &str = "no hooks are configured";
/// File paths and hook ids sit under the section heading.
const ROW_INDENT: usize = 2;
/// Contract fields sit under the hook id.
const FIELD_INDENT: usize = 4;
const FIELD_GAP: usize = 2;
const FIELD_LABELS: &[&str] = &["tools", "argv", "directory", "timeout", "environment"];

#[derive(Clone, Debug, PartialEq)]
pub(super) struct HooksOverlay {
    report: HookReport,
    trust: HooksTrust,
    /// Why the last change of `trust` was not saved.
    error: Option<String>,
    /// [`TRUST_KEY`] was pressed, for [`App::act_on_hooks_overlay`].
    changes_trust: bool,
    panel: PanelState,
}

impl HooksOverlay {
    fn new(report: HookReport, trust: HooksTrust) -> Self {
        Self {
            report,
            trust,
            error: None,
            changes_trust: false,
            panel: PanelState::default(),
        }
    }

    /// Says on the overlay why a change was not saved.
    pub(super) fn show_error(&mut self, error: String) {
        self.error = Some(error);
        // It is at the top.
        self.panel.scroll = PanelScroll::default();
    }
}

impl PanelBody for HooksOverlay {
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
        let change = self.trust.verb().map(|verb| format!("{TRUST_KEY} {verb}"));
        join_footer_parts(change.as_deref().into_iter().chain([FOOTER])).into()
    }

    fn body_lines(&self, width: usize, _now: Instant) -> Vec<Line<'static>> {
        // Right-aligned text stays clear of the scrollbar.
        let width = width.saturating_sub(1);
        let mut lines = trust_lines(self.trust, self.error.as_deref(), width);
        lines.extend(hooks_body_lines(&self.report, self.trust, width));
        lines
    }

    fn handle_key(&mut self, key: KeyEvent) -> PanelKeyOutcome {
        if (key.modifiers, key.code) != (KeyModifiers::NONE, KeyCode::Char(TRUST_KEY))
            || self.trust.verb().is_none()
        {
            return PanelKeyOutcome::Unhandled;
        }
        self.changes_trust = true;
        PanelKeyOutcome::Handled
    }
}

impl App {
    pub(super) fn show_hooks_report(&mut self, report: HookReport) {
        let overlay = HooksOverlay::new(report, self.hooks_trust());
        self.input_ui
            .set_composer(ComposerMode::Panel(PanelOverlay::Hooks(overlay)));
        self.set_status_quiet("hooks");
    }

    fn hooks_overlay_mut(&mut self) -> Option<&mut HooksOverlay> {
        match self.input_ui.composer_mut() {
            ComposerMode::Panel(PanelOverlay::Hooks(overlay)) => Some(overlay),
            _ => None,
        }
    }

    /// Shows on an open `/hooks` whether projects' hooks are trusted now.
    pub(super) fn refresh_hooks_overlay(&mut self) {
        let trust = self.hooks_trust();
        if let Some(overlay) = self.hooks_overlay_mut() {
            overlay.trust = trust;
        }
    }

    /// Does what a key pressed on `/hooks` asked for.
    pub(super) fn act_on_hooks_overlay(&mut self) {
        let Some(overlay) = self.hooks_overlay_mut() else {
            return;
        };
        if !std::mem::take(&mut overlay.changes_trust) {
            return;
        }
        overlay.error = None;
        if let Err(error) = self.change_hooks_trust() {
            self.show_settings_error(error.to_string());
        }
    }
}

/// The row that says whether projects' hooks are trusted, left out while that
/// isn't known, and `error`, with a blank row under them.
fn trust_lines(trust: HooksTrust, error: Option<&str>, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if let HooksTrust::Setting { on, overridden } = trust {
        lines.push(heading_with_status(
            hooks_trust::LABEL,
            hooks_trust::state_word(on),
            width,
        ));
        lines.extend(indented_wrapped_lines(
            &hooks_trust::applies(overridden),
            ROW_INDENT,
            width,
            Theme::dim(),
        ));
    }
    if let Some(error) = error {
        lines.extend(indented_wrapped_lines(
            error,
            ROW_INDENT,
            width,
            Theme::error(),
        ));
    }
    if !lines.is_empty() {
        lines.push(Line::default());
    }
    lines
}

fn hooks_body_lines(report: &HookReport, trust: HooksTrust, width: usize) -> Vec<Line<'static>> {
    // A file named below did not load whole, but it was found.
    let names_unloaded_file = report.skipped_untrusted.is_some()
        || report.invalid.is_some()
        || !report.missing.is_empty();
    let files_status = match report.files.len() {
        0 if names_unloaded_file => String::new(),
        count => count_status(count),
    };
    let mut lines = vec![heading_with_status("Files", &files_status, width)];
    if report.files.is_empty() && !names_unloaded_file {
        lines.extend(indented_wrapped_lines(
            NO_FILES,
            ROW_INDENT,
            width,
            Theme::dim(),
        ));
    } else {
        for file in &report.files {
            lines.extend(indented_wrapped_lines(
                file,
                ROW_INDENT,
                width,
                Theme::text(),
            ));
        }
    }
    if names_unloaded_file && !report.files.is_empty() {
        lines.push(Line::default());
    }
    for hook in &report.missing {
        let style = match hook.may_block {
            true => Theme::error(),
            false => Theme::warning(),
        };
        lines.extend(indented_wrapped_lines(
            &hook.warning(),
            ROW_INDENT,
            width,
            style,
        ));
    }
    let told = |invalid: &InvalidHooksFileView| {
        let mut missing = report.missing.iter();
        missing.any(|hook| hook.path == invalid.path && hook.error == invalid.error)
    };
    if let Some(invalid) = report.invalid.as_ref().filter(|invalid| !told(invalid)) {
        // The session keeps the hooks it runs, which the list below shows.
        lines.extend(indented_wrapped_lines(
            &format!("could not load {}: {}", invalid.path, invalid.error),
            ROW_INDENT,
            width,
            Theme::error(),
        ));
    }
    if let Some(skipped) = &report.skipped_untrusted {
        let off = if matches!(trust, HooksTrust::Setting { on: true, .. }) {
            // It opened without them.
            format!("project hooks are off in this session ({skipped})")
        } else {
            format!("project hooks are off ({skipped})")
        };
        lines.extend(indented_wrapped_lines(
            &off,
            ROW_INDENT,
            width,
            Theme::warning(),
        ));
        if trust == HooksTrust::TooOld {
            lines.extend(indented_wrapped_lines(
                "update and restart the rho daemon to trust them",
                ROW_INDENT,
                width,
                Theme::warning(),
            ));
        }
    }
    if let Some(error) = &report.skipped_untrusted_error {
        lines.extend(indented_wrapped_lines(
            &format!("could not read all untrusted hooks: {error}"),
            ROW_INDENT,
            width,
            Theme::error(),
        ));
    }

    lines.push(Line::default());
    lines.push(heading_with_status(
        "Hooks",
        &count_status(report.hooks.len()),
        width,
    ));
    if report.hooks.is_empty() {
        if !names_unloaded_file {
            lines.extend(indented_wrapped_lines(
                NO_HOOKS,
                ROW_INDENT,
                width,
                Theme::dim(),
            ));
        }
        return lines;
    }
    for (index, hook) in report.hooks.iter().enumerate() {
        if index > 0 {
            lines.push(Line::default());
        }
        lines.extend(hook_lines(hook, &report.recent_activity, width));
    }
    lines
}

fn hook_lines(
    hook: &HookContractView,
    activity: &[HookActivityView],
    width: usize,
) -> Vec<Line<'static>> {
    let indent = " ".repeat(ROW_INDENT.min(width));
    let mut lines = vec![heading_with_status(
        &format!("{indent}{}", hook.id),
        &hook.event,
        width,
    )];
    if let Some((note, style)) = status_note(hook.status) {
        lines.extend(indented_wrapped_lines(note, FIELD_INDENT, width, style));
    }
    if let Some(warning) = &hook.warning {
        lines.extend(indented_wrapped_lines(
            warning,
            FIELD_INDENT,
            width,
            Theme::warning(),
        ));
    }
    if let Some((note, style)) = failure_note(hook, activity) {
        lines.extend(indented_wrapped_lines(&note, FIELD_INDENT, width, style));
    }
    let label_width = FIELD_LABELS
        .iter()
        .copied()
        .map(display_width)
        .max()
        .unwrap_or(0);
    let layout = field_layout(width, label_width);
    let values = [
        hard_wrap(&hook.tools, layout.value_width),
        argv_rows(&hook.command, layout.value_width),
        hard_wrap(&hook.working_directory, layout.value_width),
        hard_wrap(&hook.timeout, layout.value_width),
        pack_names(&hook.environment, layout.value_width),
    ];
    debug_assert_eq!(FIELD_LABELS.len(), values.len());
    for (label, rows) in FIELD_LABELS.iter().copied().zip(values) {
        lines.extend(labeled_rows(label, rows, &layout));
    }
    lines
}

/// What a hook's status adds under its id; nothing for a hook that runs as
/// its file defines it.
fn status_note(status: HookListedStatus) -> Option<(&'static str, Style)> {
    match status {
        HookListedStatus::Active => None,
        HookListedStatus::Off => Some(("off: its file sets enabled = false", Theme::dim())),
        HookListedStatus::Untrusted => Some(("inactive", Theme::warning())),
        HookListedStatus::Pending => Some((
            "not loaded: its file changed since the session loaded its hooks",
            Theme::warning(),
        )),
        HookListedStatus::NeedsReopen => Some((
            "not loaded: the session started without hooks of its kind; open it again to load it",
            Theme::warning(),
        )),
        HookListedStatus::Stale => Some((
            "still runs: its file no longer defines it this way",
            Theme::warning(),
        )),
    }
}

/// The latest failure of a hook the session runs, dim once a later run did
/// not fail. `activity` is oldest first.
fn failure_note(hook: &HookContractView, activity: &[HookActivityView]) -> Option<(String, Style)> {
    match hook.status {
        HookListedStatus::Active | HookListedStatus::Stale => {}
        HookListedStatus::Off
        | HookListedStatus::Untrusted
        | HookListedStatus::Pending
        | HookListedStatus::NeedsReopen => return None,
    }
    let (runs_since, failure) = activity
        .iter()
        .rev()
        .filter(|run| run.hook == hook.id)
        .enumerate()
        .find_map(|(runs_since, run)| Some((runs_since, run.failure()?)))?;
    Some(if runs_since == 0 {
        (format!("failed: {failure}"), Theme::error())
    } else {
        (format!("failed earlier: {failure}"), Theme::dim())
    })
}

/// Columns for one contract field. The label yields before the value does.
struct FieldLayout {
    indent: usize,
    label_width: usize,
    value_at: usize,
    value_width: usize,
}

fn field_layout(width: usize, label_width: usize) -> FieldLayout {
    let width = width.max(1);
    let gap = FIELD_GAP.min(width.saturating_sub(2));
    let indent = FIELD_INDENT.min(width.saturating_sub(gap + 1));
    let label_width = label_width.min(width.saturating_sub(indent + gap + 1));
    let value_at = indent + label_width + gap;
    FieldLayout {
        indent,
        label_width,
        value_at,
        value_width: width.saturating_sub(value_at).max(1),
    }
}

impl FieldLayout {
    fn prefix(&self, label: &str) -> String {
        let indent = " ".repeat(self.indent.min(self.value_at));
        let shown = if self.label_width == 0 {
            String::new()
        } else {
            truncate_to(label, self.label_width)
        };
        let mut prefix = format!("{indent}{shown}");
        let used = display_width(&prefix);
        if used < self.value_at {
            prefix.push_str(&" ".repeat(self.value_at - used));
        }
        prefix
    }
}

fn labeled_rows(label: &str, mut rows: Vec<String>, layout: &FieldLayout) -> Vec<Line<'static>> {
    if rows.is_empty() {
        rows.push(String::new());
    }
    rows.into_iter()
        .enumerate()
        .map(|(index, row)| {
            let value = truncate_to(&row, layout.value_width);
            if index == 0 {
                Line::from(vec![
                    Span::styled(layout.prefix(label), Theme::dim()),
                    Span::styled(value, Theme::text()),
                ])
            } else {
                let indent = " ".repeat(layout.value_at);
                Line::from(Span::styled(format!("{indent}{value}"), Theme::text()))
            }
        })
        .collect()
}

/// One argv element per row. A space inside an argument is quoted so it cannot
/// be read as a second argument, including when the token itself wraps.
fn argv_rows(command: &[String], value_width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for arg in command {
        rows.extend(hard_wrap(&display_argv(arg), value_width));
    }
    rows
}

fn display_argv(arg: &str) -> String {
    let literal = |ch: char| ch.is_ascii_graphic() && ch != '\'';
    if !arg.is_empty() && arg.chars().all(literal) {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// Pack environment names onto rows. A name splits only when it is wider than
/// the value column.
fn pack_names(names: &[String], value_width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    let mut current = String::new();
    for name in names {
        append_token(&mut rows, &mut current, name, value_width);
    }
    if !current.is_empty() {
        rows.push(current);
    }
    rows
}

fn append_token(rows: &mut Vec<String>, current: &mut String, token: &str, value_width: usize) {
    let token_width = display_width(token);
    if current.is_empty() {
        if token_width <= value_width {
            current.push_str(token);
        } else {
            rows.extend(hard_wrap(token, value_width));
        }
        return;
    }
    if display_width(current) + 1 + token_width <= value_width {
        current.push(' ');
        current.push_str(token);
        return;
    }
    rows.push(std::mem::take(current));
    if token_width <= value_width {
        current.push_str(token);
    } else {
        rows.extend(hard_wrap(token, value_width));
    }
}

fn hard_wrap(value: &str, value_width: usize) -> Vec<String> {
    wrap_line_at_whitespace(value, value_width.max(1))
        .into_iter()
        .map(|part| part.trim_start().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

fn count_status(count: usize) -> String {
    if count == 0 {
        "none".into()
    } else {
        count.to_string()
    }
}

#[cfg(test)]
#[path = "hooks_overlay_tests.rs"]
mod tests;
