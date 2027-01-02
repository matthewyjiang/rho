//! The pull request number on the status line, as the daemon reads it.
//!
//! The daemon reads pull requests, through whichever forge serves the
//! repository; the TUI only asks. It asks when the followed session, the
//! focus or the pull request shown changes, after a command that likely
//! changed one, and then as often as the daemon's leases want. Between
//! answers, each change arrives as an event.
//!
//! While someone is likely looking ([`Focus`]) the TUI shows the pull request
//! (`rho/session/pull_request/show`): the daemon reads it every 30 seconds,
//! with whether it conflicts and what reviewers decided. Otherwise it only
//! lists it, which the daemon reads every 5 minutes, without those two: the
//! last ones read stand until the head commit moves. A command that likely
//! changed the pull request gets one show either way.
//!
//! The daemon looks a branch up for a session, so before the first prompt
//! opens one, the TUI asks about the newest saved session of the same
//! folder, whose branch is the same.
//!
//! `/pr` (`pull_request_view`) reads what is held here and shows its own pull
//! request by the same rules; what it is answered comes back here.

use crate::tui::daemon_failure::ask_on;
use std::{
    path::PathBuf,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use crossterm::event::{Event, MouseEvent, MouseEventKind};
use rho_protocol::{
    methods::{SessionPullRequestList, SessionPullRequestShow},
    BranchLookup, ErrorCode, HostPath, LinkedPullRequest, PullRequestDetail, PullRequestId,
    PullRequestMergeable, PullRequestRead, PullRequestReview, PullRequestRollup, PullRequestState,
    PullRequestSummary, PullRequestTarget, PullRequestTrouble, SessionId,
    SessionPullRequestListParams, SessionPullRequestShowParams, SessionPullRequests,
};

use super::{
    background_tasks::{TaskId, UiOutput},
    daemon_failure::DaemonFailure,
    pull_request_set::{is_looking, name_in, one_of_repos, take_summary},
    statusline::{CwdExtra, CwdExtraTone},
    App,
};
use rho_daemon_link::daemon_client::{Daemon, Link};
use rho_pull_requests::LISTED_LEASE;
use rho_sessions::session::catalog;

/// How often a pull request is shown again: the protocol's cadence, half
/// the 60 seconds its lease lasts.
pub(super) const SHOW_EVERY: Duration = Duration::from_secs(30);

/// How often the session is listed again, well within the 10 minutes its
/// lease lasts. A list reads no forge, only the checkout (two `git`
/// commands of 3 to 4 ms), so this is how soon a branch switched outside
/// the TUI is looked up.
pub(super) const LIST_EVERY: Duration = Duration::from_secs(60);

/// How often a folder's saved session is asked about while its branch is
/// looked up for the first time: no event says when that ends, as the TUI
/// does not follow that session. A lookup that fails has a trouble, which
/// ends this.
pub(super) const LOOKING_EVERY: Duration = Duration::from_secs(5);

/// How long a terminal that never reported its focus counts as looked at
/// after launch and after each key or click. As long as the daemon goes on
/// reading for a client that listed a session and went away, so a terminal
/// left alone costs no more than that at the closer cadence either.
const USED_FOR: Duration = LISTED_LEASE;

/// Whether someone is likely looking at the terminal.
#[derive(Clone, Copy, Debug)]
enum Focus {
    /// The terminal said it has the focus.
    Gained,
    /// The terminal said it has not.
    Lost,
    /// The terminal has said nothing, as tmux by default never does: how
    /// long ago it was used has to tell.
    Unreported { used: Instant },
}

impl Focus {
    fn observe(&mut self, event: &Event, now: Instant) {
        match event {
            Event::FocusGained => *self = Self::Gained,
            Event::FocusLost => *self = Self::Lost,
            Event::Key(_)
            | Event::Paste(_)
            | Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(_),
                ..
            }) => {
                if let Self::Unreported { used } = self {
                    *used = now;
                }
            }
            // The pointer may only pass over it.
            Event::Mouse(_) | Event::Resize(..) => {}
        }
    }

    fn is_looked_at(self, now: Instant) -> bool {
        match self {
            Self::Gained => true,
            Self::Lost => false,
            Self::Unreported { used } => now.saturating_duration_since(used) < USED_FOR,
        }
    }
}

/// Whose pull requests to ask about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Subject {
    /// The followed session.
    Session(SessionId),
    /// The branch checked out in this folder, where the session is not
    /// opened yet: asked through the newest session saved there.
    Folder(PathBuf),
}

/// How closely the daemon should read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Interest {
    Listed,
    /// The branch's pull request, and the one that stands in for it when it
    /// has none ([`choose`]).
    Shown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Ask {
    subject: Subject,
    interest: Interest,
}

/// What the daemon answered an [`Ask`].
#[derive(Debug)]
pub(super) struct Answer {
    pub(super) set: SessionPullRequests,
    pub(super) detail: Option<Box<PullRequestDetail>>,
}

impl Answer {
    /// Only a set, as linking answers.
    pub(super) fn of(set: SessionPullRequests) -> Self {
        Self { set, detail: None }
    }
}

/// When something `/pr` sent was sent, by what the TUI knew then.
#[derive(Clone, Copy, Debug)]
pub(super) enum Sent {
    /// At [`PullRequests::changes`]: any set that came since is at least as
    /// new.
    Ask { changes: u64 },
    /// At [`PullRequests::told`]: only a set the daemon told of since is, as
    /// it tells of a change before it answers. One only read meanwhile may be
    /// from before the act.
    Act { told: u64 },
}

/// How an ask ended.
#[derive(Debug)]
enum Outcome {
    Answered(Answer),
    /// The daemon on this connection is from before pull requests, so
    /// nothing more is asked on it.
    Unserved(Weak<Link>),
    /// It could not answer now, or there was nothing to ask about.
    Unanswered,
}

/// A finished ask.
#[derive(Debug)]
pub(super) struct Asked {
    /// [`PullRequests::changes`] when it was sent.
    changes: u64,
    outcome: Outcome,
}

/// The session's pull requests, and what the TUI last asked of them.
pub(super) struct PullRequests {
    /// All of them, as the daemon last said: each answer and event replaces
    /// the whole set.
    set: SessionPullRequests,
    /// The last detail read of the one shown.
    detail: Option<Box<PullRequestDetail>>,
    focus: Focus,
    /// The last ask, and when it was sent.
    asked: Option<(Ask, Instant)>,
    /// An ask to send whatever [`Self::asked`] says, and how it reads.
    owed: Option<PullRequestRead>,
    /// How often anything else replaced the set, to tell an answer sent
    /// before that.
    changes: u64,
    /// How often the daemon told of a set unasked ([`Sent::Act`]).
    told: u64,
    /// The last connection whose daemon serves no pull requests.
    unserved: Weak<Link>,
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
    /// Of a repository the folder holds.
    Repo(&'a HostPath, &'a PullRequestSummary),
}

/// The branch's pull request, else the newest linked one, else one of the
/// repositories the folder holds. `branch` is the one checked out.
fn choose<'a>(set: &'a SessionPullRequests, branch: Option<&str>) -> Chosen<'a> {
    let Some(looked_up) = &set.branch else {
        return Chosen::Unknown;
    };
    // A checkout `git` could not read, as when it took too long, comes as no
    // repository.
    let unread = looked_up.lookup == BranchLookup::NotGit && branch.is_some();
    let elsewhere = looked_up.branch.is_some() && looked_up.branch.as_deref() != branch;
    if unread || elsewhere {
        return Chosen::Unknown;
    }
    let newest = set.linked.iter().max_by_key(|link| link.linked_at);
    if looked_up.lookup == BranchLookup::Looking {
        // A lookup that fails may never end: a linked one still shows. One
        // that waits for the budget does end.
        return match (&looked_up.trouble, newest) {
            (None | Some(PullRequestTrouble::Paused { .. }), _) | (_, None) => Chosen::Unknown,
            (Some(_), Some(link)) => Chosen::Linked(link),
        };
    }
    if let Some(pr) = set.branch_pull_request() {
        return Chosen::Branch(pr);
    }
    if let Some(link) = newest {
        return Chosen::Linked(link);
    }
    one_of_repos(set).map_or(Chosen::Neither, |(folder, pr)| Chosen::Repo(folder, pr))
}

/// Whether `detail` is of `pr` as it is now, by what the daemon reads a new
/// detail for. A title alone moves none of it.
pub(super) fn is_current(detail: &PullRequestDetail, pr: &PullRequestSummary) -> bool {
    let read = &detail.summary;
    read.id == pr.id
        && read.state == pr.state
        && read.rollup == pr.rollup
        && same_heads(read, pr)
        && read.updated_at == pr.updated_at
}

/// Whether what `detail` says of conflicts and reviews still stands for `pr`:
/// it is current, or of the same commits. An adapter may leave the commit
/// out, and one not known is not the same.
fn stands(detail: &PullRequestDetail, pr: &PullRequestSummary) -> bool {
    let read = &detail.summary;
    let same_commits = !pr.head_oid.is_empty() && same_heads(read, pr);
    is_current(detail, pr) || (read.id == pr.id && same_commits)
}

/// Whether both are of the same commit, in every repository it changes.
pub(super) fn same_heads(one: &PullRequestSummary, other: &PullRequestSummary) -> bool {
    one.head_oid == other.head_oid && one.seen == other.seen
}

/// Whether nothing stands against merging `pr`, given whether it `merges`
/// into its base and what its `review` says.
pub(super) fn is_ready(
    pr: &PullRequestSummary,
    merges: PullRequestMergeable,
    review: PullRequestReview,
) -> bool {
    use PullRequestRollup::{None, Passing};
    pr.state == PullRequestState::Open
        && matches!(pr.rollup, Passing | None)
        && merges == PullRequestMergeable::Clean
        && matches!(
            review,
            PullRequestReview::Approved | PullRequestReview::None
        )
}

/// How `pr` stands. Only a `detail` says whether it conflicts or a reviewer
/// objects, for as long as it [`stands`]; without one, an open pull request
/// with passing checks may not be ready, so it is not said to be.
pub(super) fn tone(pr: &PullRequestSummary, detail: Option<&PullRequestDetail>) -> CwdExtraTone {
    match pr.state {
        PullRequestState::Merged => return CwdExtraTone::Accent,
        PullRequestState::Closed => return CwdExtraTone::Plain,
        PullRequestState::Open | PullRequestState::Draft => {}
        // `Unknown`, or a state a newer daemon sends.
        _ => return CwdExtraTone::Dim,
    }
    let detail = detail.filter(|detail| stands(detail, pr));
    let objected = detail.is_some_and(|detail| {
        detail.review == PullRequestReview::ChangesRequested
            || detail.mergeable == PullRequestMergeable::Conflicting
    });
    if pr.rollup == PullRequestRollup::Failing || objected {
        return CwdExtraTone::Error;
    }
    if detail.is_some_and(|detail| is_ready(pr, detail.mergeable, detail.review)) {
        CwdExtraTone::Success
    } else {
        CwdExtraTone::Dim
    }
}

/// `pr`, named `name`, as the status line shows it. One that ended says so in
/// a word, so it does not take its color to tell.
fn extra(name: &str, pr: &PullRequestSummary, detail: Option<&PullRequestDetail>) -> CwdExtra {
    let text = match pr.state {
        PullRequestState::Merged => format!(" {name} merged"),
        PullRequestState::Closed => format!(" {name} closed"),
        _ => format!(" {name}"),
    };
    CwdExtra::new(text, tone(pr, detail))
}

impl PullRequests {
    /// The TUI launched at `now`. It first asks for a fresh read: the daemon
    /// may last have read the branch long ago, and before the first prompt
    /// no event tells what it reads next.
    pub(super) fn launched(now: Instant) -> Self {
        Self {
            owed: Some(PullRequestRead::Fresh),
            ..Self::new(Focus::Unreported { used: now })
        }
    }

    /// None known, and none asked for yet.
    fn new(focus: Focus) -> Self {
        Self {
            set: SessionPullRequests::default(),
            detail: None,
            focus,
            asked: None,
            owed: None,
            changes: 0,
            told: 0,
            unserved: Weak::new(),
        }
    }

    /// Tracks the terminal's focus and use. Call for every terminal event
    /// before any exclusive screen consumes it.
    pub(super) fn observe(&mut self, event: &Event, now: Instant) {
        self.focus.observe(event, now);
    }

    /// What to ask about `subject` at `now`. Only a show can read anew, so
    /// a fresh read owed is one whoever looks; the ask after it is not.
    fn ask(&self, subject: Subject, now: Instant) -> Ask {
        let interest = if self.focus.is_looked_at(now) || self.owed == Some(PullRequestRead::Fresh)
        {
            Interest::Shown
        } else {
            Interest::Listed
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
        let looking = is_looking(&self.set);
        let every = match (&ask.subject, &ask.interest) {
            (Subject::Folder(_), _) if looking => LOOKING_EVERY,
            (_, Interest::Listed) => LIST_EVERY,
            (_, Interest::Shown) => SHOW_EVERY,
        };
        (*at + every).saturating_duration_since(now)
    }

    pub(super) fn set(&self) -> &SessionPullRequests {
        &self.set
    }

    pub(super) fn detail(&self) -> Option<&PullRequestDetail> {
        self.detail.as_deref()
    }

    pub(super) fn changes(&self) -> u64 {
        self.changes
    }

    pub(super) fn told(&self) -> u64 {
        self.told
    }

    pub(super) fn is_looked_at(&self, now: Instant) -> bool {
        self.focus.is_looked_at(now)
    }

    /// The pull request the status line shows with `branch` checked out.
    pub(super) fn shown_on(&self, branch: Option<&str>) -> Option<PullRequestId> {
        match choose(&self.set, branch) {
            Chosen::Branch(pr) | Chosen::Repo(_, pr) => Some(pr.id.clone()),
            Chosen::Linked(link) => Some(link.id.clone()),
            Chosen::Unknown | Chosen::Neither => None,
        }
    }

    /// Takes the set an event carries, or another ask answered.
    fn replaced(&mut self, set: SessionPullRequests) {
        self.changes += 1;
        self.set = set;
    }

    /// Takes how an ask ended. A set that came since it was sent is at least
    /// as new, so it stands; the detail may then be of the one before, so
    /// another is owed.
    fn ended(&mut self, asked: Asked, branch: Option<&str>, now: Instant) {
        let answer = match asked.outcome {
            Outcome::Answered(answer) => answer,
            Outcome::Unserved(link) => {
                self.unserved = link;
                return;
            }
            Outcome::Unanswered => return,
        };
        if answer.detail.is_some() {
            self.detail = answer.detail;
        }
        if asked.changes == self.changes {
            self.set = answer.set;
        } else {
            self.owe_detail(branch, now);
        }
    }

    /// Owes a show when the terminal is looked at and the one shown moved on
    /// from the detail held.
    fn owe_detail(&mut self, branch: Option<&str>, now: Instant) {
        if self.focus.is_looked_at(now) && self.owed.is_none() && self.wants_detail(branch) {
            self.owed = Some(PullRequestRead::Cached);
        }
    }

    fn mark(&self, branch: Option<&str>) -> Mark {
        let detail = self.detail.as_deref();
        match choose(&self.set, branch) {
            Chosen::Unknown => Mark::Keep,
            Chosen::Neither => Mark::Clear,
            Chosen::Branch(pr) | Chosen::Repo(_, pr) => {
                Mark::Show(extra(&name_in(&self.set, &pr.id), pr, detail))
            }
            Chosen::Linked(link) => {
                let name = name_in(&self.set, &link.id);
                Mark::Show(match &link.summary {
                    Some(pr) => extra(&name, pr, detail),
                    // Linked, and not read yet.
                    None => CwdExtra::new(format!(" {name}"), CwdExtraTone::Dim),
                })
            }
        }
    }

    /// Whether the detail held is not of the pull request shown as it is
    /// now, so another may change its color.
    fn wants_detail(&self, branch: Option<&str>) -> bool {
        let pr = match choose(&self.set, branch) {
            Chosen::Branch(pr) | Chosen::Repo(_, pr) => pr,
            Chosen::Linked(LinkedPullRequest {
                summary: Some(pr), ..
            }) => pr,
            Chosen::Linked(_) | Chosen::Unknown | Chosen::Neither => return false,
        };
        self.detail
            .as_ref()
            .is_none_or(|detail| !is_current(detail, pr))
    }
}

/// Sends `ask`, reading as `read` says, with `branch` checked out. Never
/// connects, and asks nothing on the connection `unserved`.
async fn send(
    daemon: Arc<Daemon>,
    ask: Ask,
    read: PullRequestRead,
    branch: Option<String>,
    unserved: Weak<Link>,
) -> Outcome {
    let Some(link) = daemon.current().await else {
        return Outcome::Unanswered;
    };
    if unserved.ptr_eq(&Arc::downgrade(&link)) {
        return Outcome::Unanswered;
    }
    match request(&link, ask, read, branch.as_deref()).await {
        Ok(Some(answer)) => Outcome::Answered(answer),
        Ok(None) => Outcome::Unanswered,
        Err(error) if error.error_code() == Some(ErrorCode::MethodNotFound) => {
            Outcome::Unserved(Arc::downgrade(&link))
        }
        Err(_) => Outcome::Unanswered,
    }
}

impl Subject {
    /// The session to ask about, none where the folder has none saved.
    async fn session(self) -> Option<SessionId> {
        match self {
            Self::Session(session) => Some(session),
            Self::Folder(folder) => {
                let newest = tokio::task::spawn_blocking(move || catalog::newest(&folder)).await;
                newest.ok()?.ok()?.map(SessionId::new)
            }
        }
    }

    /// Shows `target`, reading as `read` says; none when there is no session
    /// to ask about. Never connects. An error is why, for people.
    pub(super) async fn show(
        self,
        daemon: &Daemon,
        target: PullRequestTarget,
        read: PullRequestRead,
    ) -> Result<Option<Answer>, String> {
        let Some(link) = daemon.current().await else {
            return Err("the daemon is not connected".to_owned());
        };
        let Some(reader) = Reader::of(&link, self).await else {
            return Ok(None);
        };
        let answer = reader.show(target, read).await;
        answer.map(Some).map_err(|error| error.to_string())
    }
}

/// Asks about the session of a [`Subject`].
struct Reader<'a> {
    link: &'a Link,
    session: SessionId,
    /// Whether it is the one followed. The links of another, asked about for
    /// its folder, are not the new one's.
    followed: bool,
}

impl<'a> Reader<'a> {
    /// `None` when there is no session to ask about.
    async fn of(link: &'a Link, subject: Subject) -> Option<Self> {
        let followed = matches!(subject, Subject::Session(_));
        let session = subject.session().await?;
        Some(Self {
            link,
            session,
            followed,
        })
    }

    fn own(&self, mut set: SessionPullRequests) -> SessionPullRequests {
        if !self.followed {
            set.linked.clear();
        }
        set
    }

    /// `None` when the daemon can't look the session up.
    async fn list(&self) -> Result<Option<Answer>, DaemonFailure> {
        let params = SessionPullRequestListParams::new(vec![self.session.clone()]);
        let answer = ask_on::<SessionPullRequestList>(self.link, &params).await?;
        let listed = answer.sessions.into_iter().next();
        Ok(listed.map(|listed| Answer::of(self.own(listed.pull_requests))))
    }

    async fn show(
        &self,
        target: PullRequestTarget,
        read: PullRequestRead,
    ) -> Result<Answer, DaemonFailure> {
        let mut params = SessionPullRequestShowParams::new(self.session.clone(), target);
        params.read = read;
        let answer = ask_on::<SessionPullRequestShow>(self.link, &params).await?;
        Ok(Answer {
            set: self.own(answer.pull_requests),
            detail: answer.detail,
        })
    }
}

/// [`send`] on `link`; `None` when there is no session to ask about.
async fn request(
    link: &Link,
    ask: Ask,
    read: PullRequestRead,
    branch: Option<&str>,
) -> Result<Option<Answer>, DaemonFailure> {
    let Some(reader) = Reader::of(link, ask.subject).await else {
        return Ok(None);
    };
    if ask.interest == Interest::Listed {
        return reader.list().await;
    }
    let mut answer = reader.show(PullRequestTarget::Branch, read).await?;
    if !answer.set.repos.is_empty() {
        // The daemon looks up the repositories a folder holds only while the
        // session is listed: a show leases one pull request.
        let Some(listed) = reader.list().await? else {
            return Ok(None);
        };
        answer = listed;
        // A new pull request is most likely of the one used last.
        if let (PullRequestRead::Fresh, Some(last)) = (read, answer.set.repos.first()) {
            let target = PullRequestTarget::Repo {
                folder: last.folder.clone(),
            };
            if let Ok(shown) = reader.show(target, read).await {
                answer = shown;
            }
        }
    }
    let (id, target) = match choose(&answer.set, branch) {
        Chosen::Linked(linked) => {
            let pull_request = linked.url.clone();
            (&linked.id, PullRequestTarget::Linked { pull_request })
        }
        Chosen::Repo(folder, pr) => {
            let folder = folder.clone();
            (&pr.id, PullRequestTarget::Repo { folder })
        }
        Chosen::Unknown | Chosen::Neither | Chosen::Branch(_) => return Ok(Some(answer)),
    };
    let shown = answer.detail.as_ref();
    if shown.is_some_and(|detail| detail.summary.id == *id) {
        return Ok(Some(answer));
    }
    // Gone meanwhile, or not readable: what was answered before stands.
    Ok(Some(reader.show(target, read).await.unwrap_or(answer)))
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
    /// Whose pull requests to ask about; `None` once following ended.
    pub(super) fn pull_request_subject(&self) -> Option<Subject> {
        let session = &self.info.session.daemon;
        if session.ended() {
            return None;
        }
        Some(match session.id() {
            Some(id) => Subject::Session(SessionId::new(id)),
            None => Subject::Folder(session.workspace().to_path_buf()),
        })
    }

    /// What to ask the daemon at `now`; `None` once following ended.
    fn pull_request_ask(&self, now: Instant) -> Option<Ask> {
        Some(self.pull_requests.ask(self.pull_request_subject()?, now))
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
        Some(self.pull_requests.due_in(&self.pull_request_ask(now)?, now))
    }

    /// Asks the daemon for the session's pull requests once that is due.
    /// The answer arrives as [`UiOutput::PullRequests`].
    pub(super) fn refresh_pull_requests(&mut self) {
        let now = Instant::now();
        if self.asking_pull_requests() {
            return;
        }
        let Some(ask) = self
            .pull_request_ask(now)
            .filter(|ask| self.pull_requests.due_in(ask, now).is_zero())
        else {
            return;
        };
        let read = self.pull_requests.owed.take().unwrap_or_default();
        self.pull_requests.asked = Some((ask.clone(), now));
        let changes = self.pull_requests.changes;
        let daemon = self.info.session.daemon.daemon();
        let branch = self.statusline.branch().map(str::to_owned);
        let unserved = self.pull_requests.unserved.clone();
        self.tasks.spawn(
            TaskId::PullRequests,
            async move {
                Asked {
                    changes,
                    outcome: send(daemon, ask, read, branch, unserved).await,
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
        self.mark_diff_stale();
        if self.statusline.refresh_git_branch() {
            self.owe_pull_requests(PullRequestRead::Cached);
        }
    }

    /// The TUI follows another session, whose pull requests are its own.
    pub(super) fn reset_pull_requests(&mut self) {
        self.tasks.abort(|id| {
            matches!(
                id,
                TaskId::PullRequests | TaskId::PullRequestShow | TaskId::PullRequestList
            )
        });
        self.statusline.update_cwd_extra(None);
        self.pull_requests = PullRequests::new(self.pull_requests.focus);
    }

    /// After a finished shell or tool command. Asks again when HEAD moved,
    /// and for a fresh read when the command itself can create or change
    /// the branch's pull request.
    pub(super) fn refresh_git_after_command(&mut self, command: Option<&str>) {
        self.mark_diff_stale();
        let moved = self.statusline.refresh_git_branch();
        if command.is_some_and(command_may_change_pr) {
            self.owe_pull_requests(PullRequestRead::Fresh);
        } else if moved {
            self.owe_pull_requests(PullRequestRead::Cached);
        }
    }

    /// The daemon said the followed session's pull requests changed.
    pub(super) fn show_daemon_pull_requests(&mut self, set: SessionPullRequests) {
        self.pull_requests.told += 1;
        self.pull_requests.replaced(set);
        self.mark_pull_request();
        if !self.asking_pull_requests() {
            self.pull_requests
                .owe_detail(self.statusline.branch(), Instant::now());
        }
        self.owe_pull_request_view_detail();
    }

    /// Takes what an ask or an act of `/pr` answered, its set unless one
    /// that outdoes it came since it was `sent`.
    pub(super) fn take_pull_requests(&mut self, answer: Answer, sent: Sent) {
        let is_newest = match sent {
            Sent::Ask { changes } => changes == self.pull_requests.changes,
            Sent::Act { told } => told == self.pull_requests.told,
        };
        if is_newest {
            self.pull_requests.replaced(answer.set);
        }
        if let Some(detail) = answer.detail {
            self.keep_detail(detail);
        }
        self.mark_pull_request();
    }

    /// Takes what an act of `/pr` answered after the session ended: its links
    /// stay as they were.
    pub(super) fn take_pull_request_of_ended(&mut self, detail: Box<PullRequestDetail>) {
        take_summary(&mut self.pull_requests.set, &detail.summary);
        self.keep_detail(detail);
        self.mark_pull_request();
    }

    /// Holds `detail` when it is of the pull request on the status line.
    fn keep_detail(&mut self, detail: Box<PullRequestDetail>) {
        let shown = self.pull_requests.shown_on(self.statusline.branch());
        if shown.as_ref() == Some(&detail.summary.id) {
            self.pull_requests.detail = Some(detail);
        }
    }

    /// Returns whether the screen changed.
    pub(super) fn apply_pull_requests(
        &mut self,
        result: Result<Asked, tokio::task::JoinError>,
    ) -> bool {
        if let Ok(asked) = result {
            self.pull_requests
                .ended(asked, self.statusline.branch(), Instant::now());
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
        self.sync_pull_request_view();
    }
}

#[cfg(test)]
#[path = "pull_requests_tests.rs"]
mod tests;
