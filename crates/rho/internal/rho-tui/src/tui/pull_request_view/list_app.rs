//! The list of `/pr` in the app. Its sessions are those of the job list the
//! rails follow (`daemon_jobs`); their pull requests are read in the
//! background, through `listed_pull_requests`.

use std::time::Instant;

use rho_protocol::{JobSummary, SessionId};
use tokio::task::JoinError;

use super::{
    super::{
        background_tasks::{TaskId, UiOutput},
        listed_pull_requests::{self, Answered},
        overlay_panel::{reveal_panel_cursor, terminal_area},
        pull_requests::Subject,
        App, ComposerMode, DefaultTerminal, PanelOverlay,
    },
    list::List,
    tree::Tree,
};

/// A finished read for the list of `top`.
#[derive(Debug)]
pub(in crate::tui) struct ListRead {
    top: SessionId,
    answered: Answered,
}

impl App {
    /// Whether an open `/pr` goes by the daemon's jobs: it lists them, or
    /// does not know yet whether to.
    pub(in crate::tui) fn pull_request_list_open(&self) -> bool {
        match self.input_ui.composer() {
            ComposerMode::Panel(PanelOverlay::PullRequest(view)) => view.follows_jobs(),
            _ => false,
        }
    }

    /// Takes the daemon's `jobs` for an open list.
    pub(in crate::tui) fn show_pull_request_list(
        &mut self,
        jobs: &Result<Vec<JobSummary>, String>,
    ) {
        if !self.pull_request_list_open() {
            return;
        }
        let Some(Subject::Session(top)) = self.pull_request_subject() else {
            return;
        };
        let tree = match jobs {
            Ok(jobs) => Ok(Tree::of(&top, jobs)),
            Err(why) => Err(why.clone()),
        };
        let changed = self
            .pull_request_view_mut()
            .is_some_and(|view| view.show_tree(tree));
        if changed {
            self.sync_pull_request_view();
            self.refresh_pull_request_view();
        }
    }

    /// Reads the pull requests an open list is due for.
    pub(super) fn refresh_pull_request_list(&mut self, now: Instant) {
        let Some(Subject::Session(top)) = self.pull_request_subject() else {
            return;
        };
        if self.tasks.contains(|id| *id == TaskId::PullRequestList)
            || !self.pull_requests.is_looked_at(now)
        {
            return;
        }
        let list = self
            .pull_request_view_mut()
            .and_then(|view| view.list_mut());
        let due = list.map(|list| list.due(now)).unwrap_or_default();
        if due.is_empty() {
            return;
        }
        let daemon = self.info.session.daemon.daemon();
        self.tasks.spawn(
            TaskId::PullRequestList,
            async move {
                ListRead {
                    top,
                    answered: listed_pull_requests::read(&daemon, due).await,
                }
            },
            |result| UiOutput::PullRequestList(result).into(),
        );
    }

    /// Reads the list again if a read is under way, which may be from before
    /// what just changed.
    pub(super) fn restart_pull_request_list(&mut self) {
        if !self.tasks.contains(|id| *id == TaskId::PullRequestList) {
            return;
        }
        self.tasks.abort(|id| *id == TaskId::PullRequestList);
        if let Some(family) = self
            .pull_request_view_mut()
            .and_then(|view| view.family_mut())
        {
            family.list.ask_again();
        }
    }

    /// Keeps the selected row in sight when a read moved it, so `Enter` opens
    /// what one sees. One who scrolled away stays there otherwise.
    pub(in crate::tui) fn reveal_moved_pull_request(&mut self, terminal: &DefaultTerminal) {
        let Some(view) = self.pull_request_view_mut() else {
            return;
        };
        let moved = view.list_mut().is_some_and(List::take_moved);
        if let (true, Some(area)) = (moved, terminal_area(terminal)) {
            reveal_panel_cursor(view, area);
        }
    }

    /// Returns whether the screen changed.
    pub(in crate::tui) fn apply_pull_request_list(
        &mut self,
        result: Result<ListRead, JoinError>,
    ) -> bool {
        let Ok(ListRead { top, answered }) = result else {
            return false;
        };
        if self.pull_request_subject() != Some(Subject::Session(top)) {
            return false;
        }
        let Some(family) = self
            .pull_request_view_mut()
            .and_then(|view| view.family_mut())
        else {
            return false;
        };
        family.list.answered(answered);
        // The followed session's own is newer: events bring it.
        self.sync_pull_request_view();
        if let Some(view) = self.pull_request_view_mut() {
            view.open_linked();
        }
        self.refresh_pull_request_view();
        true
    }
}
