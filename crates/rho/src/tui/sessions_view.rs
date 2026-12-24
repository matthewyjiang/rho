//! The list of every session, or of one folder's, with its state (Ctrl+T,
//! `/sessions`, `/jobs` and `/resume`), and beside it what the selected one
//! wants or last said.
//!
//! It joins the saved sessions, the daemon's jobs, which the rails read
//! too, and the pull requests ([`nodes`]), orders them ([`rows`]), and
//! draws its own frame ([`draw`]). The saved sessions are read again when
//! the jobs say that one changed, never on a clock. Requests go out without
//! waiting, and one the daemon refuses shows as a notice.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
    time::Instant,
};

use crossterm::event::KeyEvent;
use rho_protocol::{DetailedSessionSummary, InputRequestId, JobKind, JobSummary, SessionId};
use tokio::sync::mpsc;

use super::{
    agent_rail::ChildTarget, click_sequence::ClickSequence, daemon_launch::DaemonLaunch,
    daemon_requests::SessionCallsRecheck, request_focus::KeyHold, session_states::SessionState,
    unfollowed_jobs::UnfollowedRead, App, ComposerMode, DefaultTerminal, PanelOverlay,
};
use crate::app::daemon_client::Daemon;

mod draw;
mod keys;
mod leftovers;
mod nodes;
mod pane;
mod pull_requests;
mod reads;
mod requests;
mod rows;
mod scope;
mod state;

use keys::{Dialog, Letters, NewSession};
pub(super) use leftovers::Leftovers;
use leftovers::Outlet;
use nodes::{Node, Sources};
use pull_requests::ListedPullRequests;
use reads::{Preview, Update, Updates};
use rows::Row;
pub(super) use scope::Scope;

/// How the last read of something the list shows ended.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Reading {
    #[default]
    Loading,
    Loaded,
    /// Why it failed.
    Unreadable(String),
}

/// The saved sessions, and when to read them again.
#[derive(Default)]
struct Saved {
    sessions: Vec<DetailedSessionSummary>,
    reading: Reading,
    under_way: bool,
    /// Something changed since the last read began, or it failed.
    outdated: bool,
}

/// Which rows show. The frame settles it, since only it knows how many fit.
#[derive(Debug, Default)]
struct Scroll {
    top: Cell<usize>,
    /// Whether the selection stays in view: until the wheel scrolls.
    follows: Cell<bool>,
    /// How many lines the last frame showed of the list, and of the
    /// selected row's ask.
    list_rows: Cell<usize>,
    ask_rows: Cell<usize>,
    /// The first line of a long ask that shows.
    ask_top: Cell<usize>,
}

pub(super) struct SessionsView {
    scope: Scope,
    title: String,
    daemon: Arc<Daemon>,
    /// Asked once a session was deleted: it may have called the person.
    calls_recheck: Option<SessionCallsRecheck>,
    /// The session this TUI follows; none before its first prompt opened it.
    followed: Option<SessionId>,
    /// What this TUI opens its sessions with.
    launch: DaemonLaunch,
    jobs: Vec<JobSummary>,
    jobs_reading: Reading,
    /// What the jobs said of every session when the saved ones were last
    /// asked for: another value means one of them changed.
    jobs_mark: Option<u64>,
    saved: Saved,
    pull_requests: ListedPullRequests,
    nodes: Vec<Node>,
    rows: Vec<Row>,
    /// The selected entry's key, and its row when it was last listed.
    selected: Option<String>,
    selected_at: usize,
    /// Whether the person chose the selection, or the list was whole when it
    /// was made: it then stays on its session however the list moves.
    settled: bool,
    unfolded: HashSet<String>,
    filter: String,
    letters: Letters,
    /// What is typed or confirmed; the keys go to it while it is open.
    dialog: Option<Dialog>,
    /// The ask on screen. Only that one is answered, and not at once.
    shown_ask: Cell<Option<ShownAsk>>,
    /// The requests answered here. A row says so only with the next jobs:
    /// until then the key answers nothing more.
    answered: HashSet<Ask>,
    previews: HashMap<SessionId, Preview>,
    preview_under_way: bool,
    /// Messages not sent, by the session each was for. Closing the list
    /// makes them, and `new_draft`, unsent text there ([`leftovers`]).
    drafts: HashMap<SessionId, String>,
    new_draft: Option<NewSession>,
    /// What the last key could not do, until the next.
    notice: Option<String>,
    clicks: ClickSequence,
    scroll: Scroll,
    /// What closing the list opens.
    opens: Option<ChildTarget>,
    updates: Updates,
    arrived: mpsc::UnboundedReceiver<Update>,
    outlet: Outlet,
    unfollowed: UnfollowedRead,
    panel: super::overlay_panel::PanelState,
}

/// What names a request: the session it is answered on, and its id there.
type Ask = (SessionId, InputRequestId);

/// The selected row's ask, as the last frame showed it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ShownAsk {
    ask: Ask,
    /// A key pressed before it could have been read was meant for what was
    /// there before, as with a request of the open session.
    hold: KeyHold,
}

impl std::fmt::Debug for SessionsView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionsView")
            .field("selected", &self.selected)
            .field("letters", &self.letters)
            .field("dialog", &self.dialog)
            .finish_non_exhaustive()
    }
}

impl SessionsView {
    fn new(
        scope: Scope,
        daemon: Arc<Daemon>,
        calls_recheck: Option<SessionCallsRecheck>,
        followed: Option<SessionId>,
        launch: DaemonLaunch,
        outlet: Outlet,
    ) -> Self {
        let (updates, arrived) = mpsc::unbounded_channel();
        let mut view = Self {
            title: scope.title(),
            scope,
            daemon,
            calls_recheck,
            followed,
            launch,
            jobs: Vec::new(),
            jobs_reading: Reading::default(),
            jobs_mark: None,
            saved: Saved::default(),
            pull_requests: ListedPullRequests::default(),
            nodes: Vec::new(),
            rows: Vec::new(),
            selected: None,
            selected_at: 0,
            settled: false,
            unfolded: HashSet::new(),
            filter: String::new(),
            letters: Letters::default(),
            dialog: None,
            shown_ask: Cell::new(None),
            answered: HashSet::new(),
            previews: HashMap::new(),
            preview_under_way: false,
            drafts: HashMap::new(),
            new_draft: None,
            notice: None,
            clicks: ClickSequence::default(),
            scroll: Scroll::default(),
            opens: None,
            updates,
            arrived,
            outlet,
            unfollowed: UnfollowedRead::default(),
            panel: super::overlay_panel::PanelState::default(),
        };
        view.scroll.follows.set(true);
        view.read_saved();
        view
    }

    // What it reads.

    fn read_saved(&mut self) {
        if std::mem::replace(&mut self.saved.under_way, true) {
            self.saved.outdated = true;
            return;
        }
        self.saved.outdated = false;
        reads::read_saved(
            Arc::clone(&self.daemon),
            /*first*/ self.saved.reading == Reading::Loading,
            self.updates.clone(),
        );
    }

    /// Asks for the pull requests that are due.
    fn read_pull_requests(&mut self) {
        let listed = self.saved.sessions.iter();
        let due = self
            .pull_requests
            .due(listed.map(|saved| &saved.summary.session), Instant::now());
        if !due.is_empty() {
            reads::read_pull_requests(Arc::clone(&self.daemon), due, self.updates.clone());
        }
    }

    /// Reads what the selected session last said, unless it was read since
    /// its last save. One file at a time: moving on reads the row the
    /// selection rests on, not each it passed.
    fn read_preview(&mut self) {
        if self.preview_under_way {
            return;
        }
        let Some(node) = self.selected_node() else {
            return;
        };
        let (Some(session), Some(saved_at)) = (&node.session, node.saved_at) else {
            return;
        };
        let read = self.previews.get(session);
        if !node.shows_preview() || read.is_some_and(|preview| preview.saved_at == saved_at) {
            return;
        }
        reads::read_preview(
            session.clone(),
            node.path.clone(),
            saved_at,
            self.updates.clone(),
        );
        self.preview_under_way = true;
    }

    /// Takes the next thing a background task has to say, or waits until the
    /// ask on screen takes keys, which the next frame says. Loses nothing
    /// when dropped before.
    pub(super) async fn update(&mut self) {
        let takes_keys = self.with_shown_ask(|shown| shown.hold.until()).flatten();
        let takes_keys = async {
            match takes_keys {
                Some(at) => tokio::time::sleep_until(at.into()).await,
                None => std::future::pending().await,
            }
        };
        // The list keeps a sender of its own, so the channel never closes.
        let arrived = tokio::select! {
            arrived = self.arrived.recv() => arrived,
            () = takes_keys => {
                self.with_shown_ask(|shown| shown.hold = KeyHold::Released);
                None
            }
        };
        if let Some(update) = arrived {
            self.apply(update);
            while let Ok(update) = self.arrived.try_recv() {
                self.apply(update);
            }
            self.rebuild();
        }
    }

    fn apply(&mut self, update: Update) {
        match update {
            Update::Saved { sessions, all } => {
                self.saved.sessions = sessions;
                if all {
                    self.saved.reading = Reading::Loaded;
                    self.read_ended();
                    self.read_pull_requests();
                }
            }
            Update::SavedUnreadable(error) => {
                self.saved.reading = Reading::Unreadable(error);
                // Tried again with the next jobs, not at once.
                self.saved.under_way = false;
                self.saved.outdated = true;
            }
            Update::PullRequests(pull_requests) => self.pull_requests.answered(pull_requests),
            Update::PullRequestsUnread(sessions) => self.pull_requests.owe(sessions),
            Update::Preview { session, preview } => {
                self.previews.insert(session, preview);
                self.preview_under_way = false;
            }
            Update::Changed => self.read_saved(),
            Update::Deleted(session) => {
                self.drafts.remove(&session);
                self.saved
                    .sessions
                    .retain(|saved| saved.summary.session != session);
                self.jobs
                    .retain(|job| job.session.as_ref() != Some(&session));
                self.read_saved();
            }
            Update::Refused(why) => self.say(why),
            Update::NotAnswered { ask, why } => {
                self.answered.remove(&ask);
                self.say(why);
            }
            Update::NotSent { session, text, why } => {
                self.put_aside(session, text);
                self.say(why);
            }
            Update::NotStarted { new, why } => {
                self.put_new_aside(new);
                self.say(why);
            }
        }
    }

    fn read_ended(&mut self) {
        self.saved.under_way = false;
        if self.saved.outdated {
            self.read_saved();
        }
    }

    /// Takes the daemon's latest jobs.
    fn show_jobs(&mut self, jobs: &[JobSummary]) {
        self.read_pull_requests();
        let mark = Some(sessions_mark(jobs));
        let news = self.jobs_mark.is_some() && self.jobs_mark != mark;
        self.jobs_mark = mark;
        if news {
            // A turn that ended may have opened one, or begun to watch it.
            // Only a loaded session runs turns.
            let loaded = jobs.iter().filter(|job| job.live.is_some());
            self.pull_requests
                .owe(loaded.filter_map(|job| job.session.clone()));
        }
        if news || (self.saved.outdated && !self.saved.under_way) {
            self.read_saved();
        }
        if self.jobs_reading == Reading::Loaded && self.jobs == jobs {
            return;
        }
        self.jobs = jobs.to_vec();
        self.jobs_reading = Reading::Loaded;
        self.rebuild();
    }

    /// The jobs could not be read: what they said before may have changed
    /// since, so none of it shows.
    fn show_jobs_unreadable(&mut self, error: &str) {
        self.jobs.clear();
        self.jobs_reading = Reading::Unreadable(error.to_owned());
        // The next jobs are another daemon's, or news: the saved sessions
        // are read again with them.
        self.saved.outdated = true;
        self.rebuild();
    }

    /// Reads the jobs itself once this TUI's session ended with its daemon.
    /// Returns whether that changed the list.
    pub(super) fn read_unfollowed(&mut self) -> bool {
        // The one the session ran in is gone, and a request to it would
        // start another.
        self.daemon = self.unfollowed.daemon();
        let Some(jobs) = self.unfollowed.poll() else {
            return false;
        };
        match jobs {
            Ok(jobs) => self.show_jobs(&jobs),
            Err(error) => self.show_jobs_unreadable(&error),
        }
        true
    }

    // What it shows.

    /// Why the list may lack sessions, or what they do now.
    fn trouble(&self) -> Option<String> {
        [&self.jobs_reading, &self.saved.reading]
            .into_iter()
            .find_map(|reading| match reading {
                Reading::Unreadable(error) => Some(format!("could not list sessions: {error}")),
                Reading::Loading | Reading::Loaded => None,
            })
    }

    fn loading(&self) -> bool {
        self.jobs_reading == Reading::Loading || self.saved.reading == Reading::Loading
    }

    /// Joins and orders everything again, keeping the selection.
    fn rebuild(&mut self) {
        self.nodes = nodes::nodes(&Sources {
            scope: &self.scope,
            jobs: &self.jobs,
            saved: &self.saved.sessions,
            pull_requests: &self.pull_requests.sets,
            followed: self.followed.as_ref(),
        });
        self.order();
    }

    /// Orders the entries again, as the filter and the folds have it.
    fn order(&mut self) {
        // What letters act on stays, though its state no longer matches or
        // it folds away: another in its place would take the next letter.
        let acts = self.letters == Letters::Act || self.dialog.is_some();
        let kept = self.selected.as_deref().filter(|_| acts);
        self.rows = rows::rows(&self.nodes, &self.unfolded, &self.filter, kept);
        match self.selected_row().filter(|_| self.settled) {
            Some(at) => self.selected_at = at,
            // The one that was selected is gone: the row in its place, on
            // which no letter acts yet.
            None if self.settled && self.selected.is_some() => {
                self.letters = Letters::Filter;
                self.select_row(self.selected_at);
            }
            None => self.select_first(),
        }
        self.settled |= !self.loading();
        self.read_preview();
    }

    /// Selects the first row worth opening: one the filter found, and not
    /// the session that is open already.
    fn select_first(&mut self) {
        let found = |row: &Row| row.matches;
        let at = self
            .rows
            .iter()
            .position(|row| found(row) && !self.nodes[row.node].here)
            .or_else(|| self.rows.iter().position(found))
            .unwrap_or(0);
        self.select_at(at);
    }

    /// Selects the entry of row `at`, whose ask or error shows from its
    /// first line when it is another.
    fn select_at(&mut self, at: usize) {
        self.selected_at = at;
        let key = self
            .rows
            .get(at)
            .map(|row| self.nodes[row.node].key.clone());
        self.select_key(key);
    }

    fn select_key(&mut self, key: Option<String>) {
        if self.selected != key {
            self.scroll.ask_top.set(0);
        }
        self.selected = key;
    }

    fn selected_row(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        // Where it was, most often.
        let is_it = |row: &Row| &self.nodes[row.node].key == selected;
        if self.rows.get(self.selected_at).is_some_and(is_it) {
            return Some(self.selected_at);
        }
        self.rows.iter().position(is_it)
    }

    fn selected_node(&self) -> Option<&Node> {
        self.selected_row()
            .map(|at| &self.nodes[self.rows[at].node])
    }

    /// What names the selected row's ask: its session and the request.
    fn selected_ask(&self) -> Option<Ask> {
        let (session, request) = self.selected_node()?.ask.as_ref()?;
        Some((session.clone(), request.id))
    }

    fn with_shown_ask<T>(&self, read: impl FnOnce(&mut ShownAsk) -> T) -> Option<T> {
        let mut shown = self.shown_ask.take()?;
        let read = read(&mut shown);
        self.shown_ask.set(Some(shown));
        Some(read)
    }

    /// A frame begins with the selected row's ask, which starts at its first
    /// line when it is another than the last frame's.
    fn begin_ask(&self) {
        let ask = self.selected_ask();
        if self.with_shown_ask(|shown| shown.ask.clone()) != ask {
            self.scroll.ask_top.set(0);
            self.shown_ask.set(ask.map(|ask| ShownAsk {
                ask,
                hold: KeyHold::UntilDrawn,
            }));
        }
    }

    /// The frame begun at `now` shows the ask, or has it scrolled away.
    fn mark_ask(&self, on_screen: bool, now: Instant) {
        self.with_shown_ask(|shown| {
            if on_screen {
                shown.hold.drawn(now);
            } else {
                shown.hold = KeyHold::UntilDrawn;
            }
        });
    }

    /// A key that would have answered came too soon. As with a request of
    /// the open session, it says that the typing goes on, and an ask that
    /// was scrolled away comes back first.
    fn ignore_answer(&mut self, now: Instant) {
        self.scroll.follows.set(true);
        self.with_shown_ask(|shown| {
            if shown.hold.holds(now) {
                shown.hold.key_ignored(now);
            }
        });
    }

    /// The selected row's ask, if the last frame showed it, it could be read
    /// by `now`, and it was not answered yet.
    fn answerable_ask(&self, now: Instant) -> Option<Ask> {
        let ask = self.selected_ask()?;
        let shown = self.with_shown_ask(|shown| shown.ask == ask && !shown.hold.holds(now));
        (shown == Some(true) && !self.answered.contains(&ask)).then_some(ask)
    }

    fn say(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    // What its keys do.

    /// Selects row `at`, or the last.
    fn select_row(&mut self, at: usize) {
        let at = at.min(self.rows.len().saturating_sub(1));
        self.select_at(at);
        self.settled = true;
        self.scroll.follows.set(true);
        self.read_preview();
    }

    /// One row up or down; past either end is the other, as in pickers.
    fn step(&mut self, by: isize) {
        let last = self.rows.len().saturating_sub(1);
        let at = self.selected_row().unwrap_or(0);
        self.select_row(match at.checked_add_signed(by) {
            Some(next) if next <= last => next,
            Some(_) => 0,
            None => last,
        });
    }

    fn step_page(&mut self, by: isize) {
        let page = self.scroll.list_rows.get().max(1) as isize;
        let at = self.selected_row().unwrap_or(0);
        self.select_row(at.saturating_add_signed(by * page));
    }

    /// A page of the selected row's ask, when it is longer than its room,
    /// less the line that shows where the page before ended.
    fn scroll_ask(&mut self, by: isize) {
        let page = self.scroll.ask_rows.get().saturating_sub(1).max(1) as isize;
        let top = &self.scroll.ask_top;
        top.set(top.get().saturating_add_signed(by * page));
    }

    fn filter_changed(&mut self) {
        self.settled = false;
        self.scroll.follows.set(true);
        self.order();
    }

    fn unfold(&mut self) {
        if let Some(selected) = self.selected.clone() {
            self.unfolded.insert(selected);
            // Chosen, though not all is loaded: it stays selected.
            self.settled = true;
            self.order();
        }
    }

    /// Folds the selected row, or from one it cannot fold, the one that
    /// started it.
    fn fold(&mut self) {
        let Some(selected) = self.selected.clone() else {
            return;
        };
        self.settled = true;
        if !self.unfolded.remove(&selected) {
            let parent = self.selected_node().and_then(|node| node.parent.clone());
            if let Some(parent) = parent {
                self.unfolded.remove(&parent);
                self.select_key(Some(parent));
                self.scroll.follows.set(true);
            }
        }
        self.order();
    }

    /// The next row after the selected that needs the person, from the top
    /// again past the end; `None` when no other does.
    fn ask_after_selected(&self) -> Option<usize> {
        let start = self.selected_row()? + 1;
        let count = self.rows.len();
        (0..count.saturating_sub(1))
            .map(|offset| (start + offset) % count)
            .find(|&at| self.nodes[self.rows[at].node].state == SessionState::NeedsYou)
    }

    fn next_ask(&mut self) {
        match self.ask_after_selected() {
            Some(at) => self.select_row(at),
            None => self.letters = Letters::Filter,
        }
    }

    /// Notes what closing the list opens. `false` when the row is of nothing
    /// that can be opened.
    fn open_selected(&mut self) -> bool {
        self.opens = None;
        let Some(node) = self.selected_node() else {
            return false;
        };
        // Open already: closing the list shows it.
        if node.here {
            return true;
        }
        let Some(opens) = node.opens.clone() else {
            self.say("the session that started it is gone");
            return false;
        };
        self.opens = Some(opens);
        true
    }
}

/// A mark of what `jobs` say of each session that its saved entry shows
/// too: it changes when a session starts, ends a turn, is seen or renamed.
fn sessions_mark(jobs: &[JobSummary]) -> u64 {
    let mut mark = DefaultHasher::new();
    for job in jobs.iter().filter(|job| job.kind == JobKind::Session) {
        job.session.hash(&mut mark);
        job.state.hash(&mut mark);
        job.seen.turn_ended_at_ms.hash(&mut mark);
        job.seen.seen_at_ms.hash(&mut mark);
        job.live
            .as_ref()
            .and_then(|live| live.title.as_ref())
            .hash(&mut mark);
    }
    mark.finish()
}

impl App {
    pub(super) fn open_sessions_view(&mut self, scope: Scope) {
        let session = &self.info.session.daemon;
        // One that was stopped stays so: only opening a session starts it.
        let daemon = if session.ended() {
            Arc::new(Daemon::for_frontend_if_running())
        } else {
            session.daemon()
        };
        let view = SessionsView::new(
            scope,
            daemon,
            session.session_calls_recheck(),
            session.id().map(SessionId::new),
            session.launch().clone(),
            self.sessions_leftovers.outlet(),
        );
        self.input_ui
            .set_composer(ComposerMode::Panel(PanelOverlay::Sessions(Box::new(view))));
        // The first list is owed now, not at the rail's next poll.
        self.owe_daemon_jobs();
    }

    pub(super) fn sessions_view_open(&self) -> bool {
        matches!(
            self.input_ui.composer(),
            ComposerMode::Panel(PanelOverlay::Sessions(_))
        )
    }

    /// The key that opens the list from the message box or the cards, and
    /// closes it.
    pub(super) fn handle_sessions_key(&mut self, key: KeyEvent) -> bool {
        if !self.info.runtime.keybindings.open_sessions_matches(key) {
            return false;
        }
        match self.input_ui.composer_mut() {
            ComposerMode::Panel(PanelOverlay::Sessions(view)) if view.holds_text() => {
                view.say("Enter sends it, Esc goes back");
            }
            ComposerMode::Panel(PanelOverlay::Sessions(_)) => self.close_panel_overlay(),
            composer => {
                if composer.is_request() {
                    self.put_request_aside();
                }
                self.leave_cards();
                if !matches!(self.input_ui.composer(), ComposerMode::Input) {
                    return false;
                }
                self.flush_pending_paste_burst();
                self.open_sessions_view(Scope::All);
            }
        }
        true
    }

    /// Shows the daemon's `jobs`, or why they could not be read, in an open
    /// list.
    pub(super) fn show_sessions_view(&mut self, jobs: &Result<Vec<JobSummary>, String>) {
        if let ComposerMode::Panel(PanelOverlay::Sessions(view)) = self.input_ui.composer_mut() {
            match jobs {
                Ok(jobs) => view.show_jobs(jobs),
                Err(error) => view.show_jobs_unreadable(error),
            }
        }
    }

    /// Reads the jobs for an open list once this TUI's session ended with
    /// its daemon, so it says that none runs and lists the jobs of the next
    /// one. Returns whether the list changed.
    pub(super) fn read_unfollowed_jobs(&mut self) -> bool {
        if !self.info.session.daemon.ended() {
            return false;
        }
        match self.input_ui.composer_mut() {
            ComposerMode::Panel(PanelOverlay::Sessions(view)) => view.read_unfollowed(),
            _ => false,
        }
    }

    /// Opens what the list that just closed asked for.
    pub(super) async fn open_from_sessions_view(&mut self, terminal: &mut DefaultTerminal) {
        if let Some(opens) = self.sessions_view_opens.take() {
            self.attach_child(opens, terminal).await;
        }
    }
}
