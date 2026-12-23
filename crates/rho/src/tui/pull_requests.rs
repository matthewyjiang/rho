//! The pull request number on the status line, as the daemon reads it.
//!
//! The daemon reads pull requests, through whichever forge serves the
//! repository; the TUI only asks. It asks when the followed session, the
//! focus or the pull request shown changes, after a command that likely
//! changed one, and then as often as the daemon's leases want. Between
//! answers, each change arrives as an event.
//!
//! While the terminal has the focus the TUI shows the pull request
//! (`rho/session/pull_request/show`): the daemon reads it every 30 seconds,
//! with whether it conflicts and what reviewers decided. Otherwise it only
//! lists it, which the daemon reads every 5 minutes, without those two.
//!
//! The daemon looks a branch up for a session, so before the first prompt
//! opens one, the TUI asks about the newest saved session of the same
//! folder, whose branch is the same.

use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use crossterm::event::Event;
use rho_protocol::{
    methods::{SessionPullRequestList, SessionPullRequestShow},
    BranchLookup, LinkedPullRequest, PullRequestDetail, PullRequestMergeable, PullRequestRead,
    PullRequestReview, PullRequestRollup, PullRequestState, PullRequestSummary, PullRequestTarget,
    SessionId, SessionPullRequestListParams, SessionPullRequestShowParams, SessionPullRequests,
};

use super::{
    background_tasks::{TaskId, UiOutput},
    statusline::{CwdExtra, CwdExtraTone},
    App,
};
use crate::{app::daemon_client::Daemon, session::catalog};

/// How often a pull request is shown again: the protocol's cadence, half
/// the 60 seconds its lease lasts.
const SHOW_EVERY: Duration = Duration::from_secs(30);

/// How often the session is listed again, well within the 10 minutes its
/// lease lasts. A list reads no forge, only the checkout (two `git`
/// commands of 3 to 4 ms), so this is how soon a branch switched outside
/// the TUI is looked up.
const LIST_EVERY: Duration = Duration::from_secs(60);

/// How often a folder's saved session is asked about while its branch is
/// looked up for the first time: no event says when that ends, as the TUI
/// does not follow that session. A lookup that fails has a trouble, which
/// ends this.
const LOOKING_EVERY: Duration = Duration::from_secs(5);

/// Whose pull requests to ask about.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Subject {
    /// The followed session.
    Session(SessionId),
    /// The branch checked out in this folder, where the session is not
    /// opened yet: asked through the newest session saved there.
    Folder(PathBuf),
}

/// How closely the daemon should read.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Interest {
    Listed,
    Shown(PullRequestTarget),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Ask {
    subject: Subject,
    interest: Interest,
}

/// What the daemon answered an [`Ask`].
#[derive(Debug)]
struct Answer {
    set: SessionPullRequests,
    detail: Option<Box<PullRequestDetail>>,
}

/// A finished ask.
#[derive(Debug)]
pub(super) struct Asked {
    /// [`PullRequests::events`] when it was sent.
    events: u64,
    /// `None` when the daemon did not answer, as one from before pull
    /// requests, or had nothing to ask about.
    answer: Option<Answer>,
}

/// The session's pull requests, and what the TUI last asked of them.
#[derive(Default)]
pub(super) struct PullRequests {
    /// All of them, as the daemon last said: each answer and event replaces
    /// the whole set.
    set: SessionPullRequests,
    /// The last detail read of the one shown. It counts only while it is
    /// of the same summary ([`tone`]).
    detail: Option<Box<PullRequestDetail>>,
    /// Whether the terminal said it has the focus. One that never reports
    /// focus stays without it, so the daemon never reads a forge often for
    /// a terminal nobody may be looking at.
    focused: bool,
    /// The last ask, and when it was sent.
    asked: Option<(Ask, Instant)>,
    /// An ask to send whatever [`Self::asked`] says, and how it reads.
    owed: Option<PullRequestRead>,
    /// How many events replaced the set, to tell an answer sent before one.
    events: u64,
}

/// What the status line shows.
#[derive(Debug, PartialEq, Eq)]
enum Mark {
    /// Nothing new is known: what it shows stays.
    Keep,
    Clear,
    Show(CwdExtra),
}

/// The pull request to show.
enum Chosen<'a> {
    /// The daemon has not looked the branch up, or did for another branch
    /// than the one checked out.
    Unknown,
    Neither,
    Branch(&'a PullRequestSummary),
    Linked(&'a LinkedPullRequest),
}

/// The branch's pull request, else the newest linked one. `branch` is the
/// one checked out.
fn choose<'a>(set: &'a SessionPullRequests, branch: Option<&str>) -> Chosen<'a> {
    let Some(looked_up) = &set.branch else {
        return Chosen::Unknown;
    };
    if looked_up.lookup == BranchLookup::Looking
        || (looked_up.branch.is_some() && looked_up.branch.as_deref() != branch)
    {
        return Chosen::Unknown;
    }
    if let Some(pr) = set.branch_pull_request() {
        return Chosen::Branch(pr);
    }
    set.linked
        .iter()
        .max_by_key(|link| link.linked_at)
        .map_or(Chosen::Neither, Chosen::Linked)
}

/// How `pr` stands. Only a `detail` of this very summary says whether it
/// conflicts or a reviewer objects; without one, an open pull request with
/// passing checks may not be ready, so it is not said to be.
fn tone(pr: &PullRequestSummary, detail: Option<&PullRequestDetail>) -> CwdExtraTone {
    match pr.state {
        PullRequestState::Merged => return CwdExtraTone::Accent,
        PullRequestState::Closed => return CwdExtraTone::Plain,
        PullRequestState::Open | PullRequestState::Draft => {}
        // `Unknown`, or a state a newer daemon sends.
        _ => return CwdExtraTone::Dim,
    }
    let detail = detail.filter(|detail| detail.summary == *pr);
    let objected = detail.is_some_and(|detail| {
        detail.review == PullRequestReview::ChangesRequested
            || detail.mergeable == PullRequestMergeable::Conflicting
    });
    if pr.rollup == PullRequestRollup::Failing || objected {
        return CwdExtraTone::Error;
    }
    let checked = matches!(
        pr.rollup,
        PullRequestRollup::Passing | PullRequestRollup::None
    );
    let mergeable = detail.is_some_and(|detail| {
        detail.mergeable == PullRequestMergeable::Clean
            && matches!(
                detail.review,
                PullRequestReview::Approved | PullRequestReview::None
            )
    });
    if pr.state == PullRequestState::Open && checked && mergeable {
        CwdExtraTone::Success
    } else {
        CwdExtraTone::Dim
    }
}

/// `pr` as the status line shows it. One that ended says so in a word, so
/// it does not take its color to tell.
fn extra(pr: &PullRequestSummary, detail: Option<&PullRequestDetail>) -> CwdExtra {
    let number = pr.id.number;
    let text = match pr.state {
        PullRequestState::Merged => format!(" #{number} merged"),
        PullRequestState::Closed => format!(" #{number} closed"),
        _ => format!(" #{number}"),
    };
    CwdExtra::new(text, tone(pr, detail))
}

impl PullRequests {
    /// Tracks the terminal's focus. Call for every terminal event before
    /// any exclusive screen consumes it.
    pub(super) fn observe_focus(&mut self, event: &Event) {
        match event {
            Event::FocusGained => self.focused = true,
            Event::FocusLost => self.focused = false,
            Event::Key(_) | Event::Mouse(_) | Event::Paste(_) | Event::Resize(..) => {}
        }
    }

    /// What to ask about `subject`, with `branch` checked out.
    fn ask(&self, subject: Subject, branch: Option<&str>) -> Ask {
        let interest = if !self.focused {
            Interest::Listed
        } else if let Chosen::Linked(link) = choose(&self.set, branch) {
            Interest::Shown(PullRequestTarget::Linked {
                pull_request: link.url.clone(),
            })
        } else {
            Interest::Shown(PullRequestTarget::Branch)
        };
        Ask { subject, interest }
    }

    /// How long from `now` until `ask` is due; zero once it is.
    fn due_in(&self, ask: &Ask, now: Instant) -> Duration {
        let Some((_, at)) = self
            .asked
            .as_ref()
            .filter(|(asked, _)| self.owed.is_none() && asked == ask)
        else {
            return Duration::ZERO;
        };
        let looking = self.set.branch.as_ref().is_some_and(|branch| {
            branch.lookup == BranchLookup::Looking && branch.trouble.is_none()
        });
        let every = match (&ask.subject, &ask.interest) {
            (Subject::Folder(_), _) if looking => LOOKING_EVERY,
            (_, Interest::Listed) => LIST_EVERY,
            (_, Interest::Shown(_)) => SHOW_EVERY,
        };
        (*at + every).saturating_duration_since(now)
    }

    /// Takes the set an event carries.
    fn replaced(&mut self, set: SessionPullRequests) {
        self.events += 1;
        self.set = set;
    }

    /// Takes an answer. An event that came since it was asked for is at
    /// least as new, so its set stands.
    fn answered(&mut self, asked: Asked) {
        let Some(answer) = asked.answer else {
            return;
        };
        if asked.events == self.events {
            self.set = answer.set;
        }
        if answer.detail.is_some() {
            self.detail = answer.detail;
        }
    }

    fn mark(&self, branch: Option<&str>) -> Mark {
        match choose(&self.set, branch) {
            Chosen::Unknown => Mark::Keep,
            Chosen::Neither => Mark::Clear,
            Chosen::Branch(pr) => Mark::Show(extra(pr, self.detail.as_deref())),
            Chosen::Linked(link) => Mark::Show(match &link.summary {
                Some(pr) => extra(pr, self.detail.as_deref()),
                // Linked, and not read yet.
                None => CwdExtra::new(format!(" #{}", link.id.number), CwdExtraTone::Dim),
            }),
        }
    }

    /// Whether the detail held is not of the pull request shown as it is
    /// now, so its color waits for another.
    fn wants_detail(&self, branch: Option<&str>) -> bool {
        let pr = match choose(&self.set, branch) {
            Chosen::Branch(pr) => pr,
            Chosen::Linked(LinkedPullRequest {
                summary: Some(pr), ..
            }) => pr,
            Chosen::Linked(_) | Chosen::Unknown | Chosen::Neither => return false,
        };
        self.detail
            .as_ref()
            .is_none_or(|detail| detail.summary != *pr)
    }
}

/// Sends `ask`, reading as `read` says; `None` when the daemon did not
/// answer. Never connects.
async fn send(daemon: Arc<Daemon>, ask: Ask, read: PullRequestRead) -> Option<Answer> {
    let link = daemon.current().await?;
    let (session, followed) = match ask.subject {
        Subject::Session(session) => (session, true),
        Subject::Folder(folder) => {
            let newest = tokio::task::spawn_blocking(move || newest_saved(&folder));
            (newest.await.ok()??, false)
        }
    };
    // Showing a linked one leases only it: the list keeps the branch looked
    // up too, for when it gets a pull request of its own.
    let listed = match &ask.interest {
        Interest::Shown(PullRequestTarget::Branch) => None,
        Interest::Listed | Interest::Shown(_) => {
            let params = SessionPullRequestListParams::new(vec![session.clone()]);
            let answer = link.request::<SessionPullRequestList>(&params).await.ok()?;
            answer.sessions.into_iter().next().map(|listed| Answer {
                set: listed.pull_requests,
                detail: None,
            })
        }
    };
    let shown = match ask.interest {
        Interest::Listed => None,
        Interest::Shown(target) => {
            let mut params = SessionPullRequestShowParams::new(session, target);
            params.read = read;
            let answer = link.request::<SessionPullRequestShow>(&params).await.ok();
            answer.map(|answer| Answer {
                set: answer.pull_requests,
                detail: answer.detail,
            })
        }
    };
    let mut answer = shown.or(listed)?;
    if !followed {
        // Another session's links are not the new one's.
        answer.set.linked.clear();
    }
    Some(answer)
}

/// The newest session saved in `folder`. Blocking.
fn newest_saved(folder: &Path) -> Option<SessionId> {
    let page = catalog::list(Some(folder), None, NonZeroUsize::MIN).ok()?;
    let newest = page.sessions.into_iter().next()?;
    Some(SessionId::new(newest.id))
}

/// True when a finished shell command likely created, closed, or retargeted
/// the current-branch PR.
///
/// One split over `command`, no allocation. Finds `gh` later followed by `pr`,
/// or `git` later followed by `push`, after a path/`.exe` basename. Not limited
/// to argv0, so `sudo gh pr create` and `cd src && git push` match. A hit only
/// has the daemon read it again.
fn command_may_change_pr(command: &str) -> bool {
    let mut saw_gh = false;
    let mut saw_git = false;
    for token in command
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '`'))
        .filter(|token| !token.is_empty())
    {
        let name = tool_name(token);
        if name.eq_ignore_ascii_case("gh") {
            saw_gh = true;
        } else if saw_gh && name.eq_ignore_ascii_case("pr") {
            return true;
        } else if name.eq_ignore_ascii_case("git") {
            saw_git = true;
        } else if saw_git && name.eq_ignore_ascii_case("push") {
            return true;
        }
    }
    false
}

fn tool_name(token: &str) -> &str {
    let name = token.rsplit(['/', '\\']).next().unwrap_or(token);
    let Some(stem) = name.len().checked_sub(4).and_then(|end| name.get(..end)) else {
        return name;
    };
    if name[stem.len()..].eq_ignore_ascii_case(".exe") {
        stem
    } else {
        name
    }
}

impl App {
    /// What to ask the daemon now; `None` once following ended.
    fn pull_request_ask(&self) -> Option<Ask> {
        let session = &self.info.session.daemon;
        if session.ended() {
            return None;
        }
        let subject = match session.id() {
            Some(id) => Subject::Session(SessionId::new(id)),
            None => Subject::Folder(session.workspace().to_path_buf()),
        };
        Some(self.pull_requests.ask(subject, self.statusline.branch()))
    }

    fn asking_pull_requests(&self) -> bool {
        self.tasks.contains(|id| *id == TaskId::PullRequests)
    }

    /// How long until the pull requests are asked for again; `None` while
    /// an ask runs, whose end wakes the loop, or when none will follow.
    pub(super) fn pull_requests_due_in(&self, now: Instant) -> Option<Duration> {
        if self.asking_pull_requests() {
            return None;
        }
        Some(self.pull_requests.due_in(&self.pull_request_ask()?, now))
    }

    /// Asks the daemon for the session's pull requests once that is due.
    /// The answer arrives as [`UiOutput::PullRequests`].
    pub(super) fn refresh_pull_requests(&mut self) {
        let now = Instant::now();
        if self.asking_pull_requests() {
            return;
        }
        let Some(ask) = self
            .pull_request_ask()
            .filter(|ask| self.pull_requests.due_in(ask, now).is_zero())
        else {
            return;
        };
        let read = self.pull_requests.owed.take().unwrap_or_default();
        self.pull_requests.asked = Some((ask.clone(), now));
        let events = self.pull_requests.events;
        let daemon = self.info.session.daemon.daemon();
        self.tasks.spawn(
            TaskId::PullRequests,
            async move {
                Asked {
                    events,
                    answer: send(daemon, ask, read).await,
                }
            },
            |result| UiOutput::PullRequests(result).into(),
        );
    }

    /// Asks again at once, in place of an ask under way.
    fn owe_pull_requests(&mut self, read: PullRequestRead) {
        self.tasks.abort(|id| *id == TaskId::PullRequests);
        self.pull_requests.owed = Some(read);
    }

    /// Focus: HEAD may have moved in the background. The focus itself makes
    /// the next ask a show.
    pub(super) fn refresh_workspace_on_focus(&mut self) {
        if self.statusline.refresh_git_branch() {
            self.owe_pull_requests(PullRequestRead::Cached);
        }
    }

    /// The TUI follows another session, in `info.runtime.cwd`: the branch
    /// and pull requests shown are that session's.
    pub(super) fn reset_pull_requests(&mut self) {
        self.statusline.move_to(self.info.runtime.cwd.clone());
        self.tasks.abort(|id| *id == TaskId::PullRequests);
        self.pull_requests = PullRequests {
            focused: self.pull_requests.focused,
            ..PullRequests::default()
        };
    }

    /// After a finished shell or tool command. Asks again when HEAD moved,
    /// and for a fresh read when the command itself can create or change
    /// the branch's pull request.
    pub(super) fn refresh_git_after_command(&mut self, command: Option<&str>) {
        let moved = self.statusline.refresh_git_branch();
        if command.is_some_and(command_may_change_pr) {
            self.owe_pull_requests(PullRequestRead::Fresh);
        } else if moved {
            self.owe_pull_requests(PullRequestRead::Cached);
        }
    }

    /// The daemon said the followed session's pull requests changed.
    pub(super) fn show_daemon_pull_requests(&mut self, set: SessionPullRequests) {
        self.pull_requests.replaced(set);
        self.mark_pull_request();
        if self.pull_requests.focused
            && self.pull_requests.owed.is_none()
            && !self.asking_pull_requests()
            && self.pull_requests.wants_detail(self.statusline.branch())
        {
            self.pull_requests.owed = Some(PullRequestRead::Cached);
        }
    }

    /// Returns whether the screen changed.
    pub(super) fn apply_pull_requests(
        &mut self,
        result: Result<Asked, tokio::task::JoinError>,
    ) -> bool {
        if let Ok(asked) = result {
            self.pull_requests.answered(asked);
            self.mark_pull_request();
        }
        true
    }

    fn mark_pull_request(&mut self) {
        // The daemon may have seen a branch switch first.
        if self.statusline.refresh_git_branch() {
            self.owe_pull_requests(PullRequestRead::Cached);
        }
        match self.pull_requests.mark(self.statusline.branch()) {
            Mark::Keep => {}
            Mark::Clear => self.statusline.update_cwd_extra(None),
            Mark::Show(extra) => self.statusline.update_cwd_extra(Some(extra)),
        }
    }
}

#[cfg(test)]
#[path = "pull_requests_tests.rs"]
mod tests;
