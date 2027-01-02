//! What the top right corner says for two seconds: what was copied, in a box,
//! and under it how an action went.

use std::{
    io,
    time::{Duration, Instant},
};

use ratatui::{layout::Rect, style::Style, Frame};
use rho_tui_parts::{draw_notices, NoticeFrame};

use super::{clipboard::CopyOutcome, render::truncate_one_line, theme::Theme, App};

const DURATION: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Success,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Notice {
    message: String,
    tone: Tone,
    visible_until: Instant,
}

impl Notice {
    pub(super) fn new(message: impl Into<String>, tone: Tone, now: Instant) -> Self {
        Self {
            message: message.into(),
            tone,
            visible_until: now + DURATION,
        }
    }

    /// How copying `characters` of text went.
    pub(super) fn copied(result: io::Result<CopyOutcome>, characters: usize, now: Instant) -> Self {
        let unit = if characters == 1 { "char" } else { "chars" };
        let (message, tone) = match result {
            Ok(CopyOutcome::Confirmed) => (format!("{characters} {unit} copied"), Tone::Success),
            Ok(CopyOutcome::SentToTerminal) => (
                format!("{characters} {unit} sent to terminal"),
                Tone::Warning,
            ),
            Err(error) => (format!("copy failed: {error}"), Tone::Error),
        };
        Self::new(message, tone, now)
    }

    #[cfg(test)]
    pub(super) fn message(&self) -> &str {
        &self.message
    }

    pub(super) fn visible_until(&self) -> Instant {
        self.visible_until
    }

    pub(super) fn is_visible(&self, now: Instant) -> bool {
        now < self.visible_until
    }
}

/// What the corner has to say.
#[derive(Default)]
pub(super) struct Notices<'a> {
    pub(super) copied: Option<&'a Notice>,
    pub(super) status: Option<(&'a str, Tone)>,
}

impl Notices<'_> {
    pub(super) fn draw(&self, frame: &mut Frame<'_>, area: Rect) {
        let notices = self.parts(usize::from(area.width));
        draw_notices(frame, area, Theme::surface(), &notices);
    }

    /// No box around the status: what looks for diagrams on the screen takes
    /// `┌` for one.
    fn parts(&self, width: usize) -> Vec<rho_tui_parts::Notice<'_>> {
        let copied = self.copied.map(|notice| rho_tui_parts::Notice {
            text: notice.message.as_str().into(),
            style: tone_style(notice.tone),
            frame: NoticeFrame::Box,
        });
        let status = self.status.map(|(message, tone)| rho_tui_parts::Notice {
            text: truncate_one_line(message, width.saturating_sub(2).max(1)).into(),
            style: tone_style(tone),
            frame: NoticeFrame::Plain,
        });
        copied.into_iter().chain(status).collect()
    }
}

/// Decide whether `set_status` should open the corner toast.
///
/// Keep outcomes, errors, and actionable feedback. Drop:
/// - idle / mode labels already mirrored by the composer or activity rail
/// - routine progress that repeats every step or tool phase
/// - picker and editor chrome whose title is already on screen
pub(super) fn should_toast(message: &str) -> bool {
    !is_routine_status(message)
}

fn is_routine_status(message: &str) -> bool {
    let message = message.trim();
    if message.is_empty() {
        return true;
    }

    // Exact mode labels and progress already covered by activity / composer UI.
    if matches!(
        message,
        "ready"
            | "running"
            | "config"
            | "skills"
            | "workflows"
            | "error"
            | "approval requested"
            | "compacting context"
            | "retrying provider response"
            | "rate limited · retrying"
            | "loading models"
            | "refreshing model list"
            | "checking usage limits"
            | "usage limits"
            | "doctor"
            | "fetching latest changelog"
            | "waiting for delegated agents"
            | "waiting for approval"
            | "waiting for your answers"
            | "keyboard shortcuts"
            | "runtime info"
            | "web search config"
            | "changelog usage"
    ) {
        return true;
    }

    let lower = message.to_ascii_lowercase();

    // Prefixes for step/tool progress and open picker/editor chrome.
    if lower.starts_with("running step ")
        || lower.starts_with("running ")
        || lower.starts_with("select ")
        || lower.starts_with("edit ")
        || lower.starts_with("confirm ")
        || lower.starts_with("choose ")
        || lower.starts_with("extracting ")
        || lower.starts_with("checking ")
        || lower.starts_with("fetching ")
        || lower.starts_with("loading ")
        || lower.starts_with("refreshing ")
        || lower.starts_with("waiting for ")
        || lower.starts_with("starting ")
        || lower.starts_with("retrying provider")
        || lower.starts_with("rate limited")
        || lower.starts_with("switch ")
        || lower.starts_with("opening a herdr pane ")
    {
        return true;
    }

    // Picker titles set as status when opening or navigating menus. Compared
    // case-insensitively because titles use display casing.
    matches!(
        lower.as_str(),
        "config · saves automatically"
            | "conversation tree"
            | "inline shell"
            | "keyboard shortcuts"
            | "loaded agents"
            | "loaded skills"
            | "permission mode"
            | "refresh model lists"
            | "resume session"
            | "web search config"
            | "workspace rewind"
            | "workflows"
    )
}

/// Map free-form status text to a tone at the `set_status` boundary.
///
/// The overlay stores an explicit [`Tone`] and does not reclassify text.
pub(super) fn tone_for_message(message: &str) -> Tone {
    let message = message.to_ascii_lowercase();
    if contains_any(
        &message,
        &[
            "fail",
            "error",
            "rejected",
            "unavailable",
            "invalid",
            "conflict",
            "could not",
            "cannot",
            "incomplete",
        ],
    ) {
        return Tone::Error;
    }
    if contains_any(
        &message,
        &[
            "saved",
            "complete",
            "attached",
            "loaded",
            "cleared",
            "done",
            "inserted",
            "updated",
            "renamed",
            "exported",
            "deleted",
            "success",
            "unchanged",
        ],
    ) {
        return Tone::Success;
    }
    Tone::Warning
}

fn contains_any(message: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| message.contains(needle))
}

fn tone_style(tone: Tone) -> Style {
    match tone {
        Tone::Success => Theme::success(),
        Tone::Warning => Theme::warning(),
        Tone::Error => Theme::error(),
    }
}

impl App {
    /// Without a status it warns about what the composer holds.
    pub(super) fn draw_notices(&self, frame: &mut Frame<'_>, area: Rect, now: Instant) {
        let visible = |notice: &&Notice| notice.is_visible(now);
        let status = self.status_notice.as_ref().filter(visible);
        let status = self
            .history_status()
            .map(|message| (message, Tone::Success))
            .or(status.map(|notice| (notice.message.as_str(), notice.tone)))
            .or_else(|| Some((self.unsent_command_notice()?, Tone::Warning)));
        let copied = self.chat.copy_notice().filter(visible);
        Notices { copied, status }.draw(frame, area);
    }
}

#[cfg(test)]
#[path = "notices_tests.rs"]
mod tests;
