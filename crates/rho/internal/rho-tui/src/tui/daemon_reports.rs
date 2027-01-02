//! `/context` and `/hooks` against a daemon session: the daemon reads the
//! report from the session it owns, and the overlay opens when it answers.
//! `/hooks` first asks the daemon to reload the session's hooks; reading a
//! report alone never changes the session.
//!
//! An answer opens its overlay only while the person still waits on it:
//! [`App::awaited_daemon_report`] names the report asked for last, and a
//! prompt or a switch to another session stops the wait, so an answer that
//! arrives after the person moved on is dropped.
//!
//! `/info` reads its Compaction section the same way, into the overlay it
//! already opened: no one waits on that answer, so it changes no status and
//! is dropped once the overlay closed. The daemon refuses the read during a
//! turn, so [`InfoCompactionRead`] asks again when the turn ends.

use rho_protocol::{SessionReport, SessionReportData};

use super::{App, Entry, PanelOverlay};
use rho_sessions::{
    app::{compaction_report::CompactionReport, context_report::ContextReport},
    hooks::{HookReport, MissingHookView},
};

const UNKNOWN_REPORT: &str = "this rho does not know the report";

/// Why the daemon did not answer a report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReportRefusal {
    pub(super) message: String,
    /// The session was in a turn or a change: the report can be read once
    /// that ends.
    pub(super) busy: bool,
}

impl From<String> for ReportRefusal {
    fn from(message: String) -> Self {
        Self {
            message,
            busy: false,
        }
    }
}

/// Where the open `/info` overlay's read of a daemon session's Compaction
/// section stands. Each step returns the next state and whether to ask the
/// daemon now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum InfoCompactionRead {
    /// Nothing waits for the section.
    #[default]
    Idle,
    /// Asked. `turn_rested` once a turn ended since: a refusal as busy is
    /// then of that turn, and the read can go again at once.
    Asked { turn_rested: bool },
    /// The session is in a turn: asked when it ends.
    AwaitingRest,
}

impl InfoCompactionRead {
    fn opened(in_turn: bool) -> (Self, bool) {
        if in_turn {
            (Self::AwaitingRest, false)
        } else {
            (Self::Asked { turn_rested: false }, true)
        }
    }

    fn turn_rested(self) -> (Self, bool) {
        match self {
            Self::Idle => (Self::Idle, false),
            Self::Asked { .. } => (Self::Asked { turn_rested: true }, false),
            Self::AwaitingRest => (Self::Asked { turn_rested: false }, true),
        }
    }

    fn refused_as_busy(self) -> (Self, bool) {
        match self {
            Self::Asked { turn_rested: true } => (Self::Asked { turn_rested: false }, true),
            Self::Asked { turn_rested: false } | Self::AwaitingRest => (Self::AwaitingRest, false),
            Self::Idle => (Self::Idle, false),
        }
    }
}

/// What the person asked to see, for the status line and a refusal.
fn name(report: SessionReport) -> &'static str {
    match report {
        SessionReport::Context => "context",
        SessionReport::Hooks => "hooks",
        SessionReport::Compaction => "compaction",
        // `SessionReport` is non-exhaustive; the TUI asks only for the above.
        _ => "report",
    }
}

impl App {
    /// Asks the daemon for `report` on the followed session.
    pub(super) fn request_daemon_report(&mut self, report: SessionReport) {
        let asked = self.info.session.daemon.inspect(report);
        self.await_daemon_report(report, asked);
    }

    /// Asks the daemon to reload the followed session's hooks, then for its
    /// hooks report, for `/hooks`.
    pub(super) fn reload_daemon_hooks(&mut self) {
        // Nothing to reload yet, but the files may be right by now.
        if self.info.session.daemon.is_draft() {
            self.read_missing_hooks();
        }
        let asked = self.info.session.daemon.reload_hooks();
        self.await_daemon_report(SessionReport::Hooks, asked);
    }

    /// Says why `/hooks` could not reload the hooks, once until the reason
    /// changes or a reload works. The report that follows shows the hooks
    /// the session keeps. A refusal is dropped once the person moved on.
    pub(super) fn show_hooks_reload(&mut self, refused: Option<String>) {
        if refused.is_some() && self.awaited_daemon_report != Some(SessionReport::Hooks) {
            return;
        }
        if refused == self.hooks_refusal_shown {
            return;
        }
        if let Some(reason) = &refused {
            self.insert_entry(&Entry::Error(format!("could not reload hooks: {reason}")));
        }
        self.hooks_refusal_shown = refused;
    }

    fn await_daemon_report(&mut self, report: SessionReport, asked: anyhow::Result<()>) {
        match asked {
            Ok(()) => {
                self.awaited_daemon_report = Some(report);
                self.set_status_quiet(format!("reading {}", name(report)));
            }
            Err(error) => self.insert_entry(&Entry::Error(format!(
                "could not read {}: {error}",
                name(report)
            ))),
        }
    }

    /// Reads the Compaction section of the `/info` overlay just opened: now,
    /// or once the turn under way ends.
    pub(super) fn open_daemon_info_compaction(&mut self) {
        // Nothing to ask a session not opened yet, which says so rather
        // than leave the section out.
        if self.info.session.daemon.is_draft() {
            self.apply_info_compaction(Err("the session opens with its first prompt".to_owned()));
            return;
        }
        let step = InfoCompactionRead::opened(self.daemon_turn_runs());
        self.step_info_compaction(step);
    }

    /// A turn of the daemon session ended: a read that waited for it goes.
    pub(super) fn daemon_turn_rested_for_info(&mut self) {
        let step = self.info_compaction_read.turn_rested();
        self.step_info_compaction(step);
    }

    fn step_info_compaction(&mut self, (next, ask): (InfoCompactionRead, bool)) {
        // An overlay that closed, however it did, waits for nothing.
        if !matches!(self.window.panel(), Some(PanelOverlay::Info(_))) {
            self.info_compaction_read = InfoCompactionRead::Idle;
            return;
        }
        self.info_compaction_read = next;
        if !ask {
            return;
        }
        if let Err(error) = self.info.session.daemon.inspect(SessionReport::Compaction) {
            self.info_compaction_read = InfoCompactionRead::Idle;
            self.apply_info_compaction(Err(error.to_string()));
        }
    }

    fn show_daemon_info_compaction(&mut self, result: Result<SessionReportData, ReportRefusal>) {
        match result {
            Err(refusal) if refusal.busy => {
                let (next, ask) = self.info_compaction_read.refused_as_busy();
                // Until the read goes again the section says why it waits:
                // a job other than the session's turn may hold the session,
                // and no turn of this session need ever end.
                if !ask {
                    self.apply_info_compaction(Err(refusal.message));
                }
                self.step_info_compaction((next, ask));
            }
            result => {
                self.info_compaction_read = InfoCompactionRead::Idle;
                self.apply_info_compaction(match result {
                    Ok(SessionReportData::Compaction(report)) => {
                        Ok(CompactionReport::from(report.as_ref()))
                    }
                    Ok(_) => Err(UNKNOWN_REPORT.to_owned()),
                    Err(refusal) => Err(refusal.message),
                });
            }
        }
    }

    /// Opens the overlay for a report the daemon answered with.
    pub(super) fn show_daemon_report(
        &mut self,
        report: SessionReport,
        result: Result<SessionReportData, ReportRefusal>,
    ) {
        if report == SessionReport::Compaction {
            return self.show_daemon_info_compaction(result);
        }
        let result = result.map_err(|refusal| refusal.message);
        if let Ok(SessionReportData::Hooks(report)) = &result {
            self.show_missing_hooks(report.missing.iter().map(MissingHookView::from).collect());
        }
        // An answer to a report the person asked for before another, or
        // before moving on, is not what they wait on.
        if self.awaited_daemon_report != Some(report) {
            return;
        }
        self.awaited_daemon_report = None;
        // A late answer must not replace what the person opened meanwhile.
        if result.is_ok() && !self.message_focused() {
            return;
        }
        let shown = match result {
            Ok(SessionReportData::Context(report)) => {
                self.show_context_report(ContextReport::from(&report));
                Ok(())
            }
            Ok(SessionReportData::Hooks(report)) => {
                self.show_hooks_report(HookReport::from(&report));
                Ok(())
            }
            Ok(_) => Err(UNKNOWN_REPORT.to_owned()),
            Err(error) => Err(error),
        };
        if let Err(error) = shown {
            self.insert_entry(&Entry::Error(format!(
                "could not read {}: {error}",
                name(report)
            )));
            self.set_status_quiet(format!("could not read {}", name(report)));
        }
    }
}

#[cfg(test)]
#[path = "daemon_reports_tests.rs"]
mod tests;
