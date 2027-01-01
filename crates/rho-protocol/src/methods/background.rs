//! A session's background work: what its turns started that runs on its
//! own, which attached clients follow and may stop, and any client lists
//! for every loaded session at once, and what of it ended, which the daemon
//! keeps for each session.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::SessionId;

/// Stop one piece of a loaded session's background work. Answered once the
/// stop is asked for, not once the work ended: a
/// [`super::SessionEvent::Background`] that no longer lists it as running
/// says that. Work the session does not know, or that already ended, is
/// [`crate::ErrorCode::InvalidParams`]; an unloaded session is
/// [`crate::ErrorCode::SessionNotLoaded`].
pub const SESSION_BACKGROUND_STOP: &str = "rho/session/background/stop";

/// Hold a loaded session's background results for its next turn: until a
/// turn of the session's begins, the daemon starts no turn of its own to
/// give the model the results of work that finished, even for a session
/// it wakes ([`super::IdleWake::Turn`]), and the session's background work,
/// running or ended, keeps it neither loaded, nor an upgrade waiting, nor
/// from settling: an idle unload ends what still runs and drops the
/// results. The next turn takes the results, and ends the hold.
///
/// For a client that stops a session's work as it closes it, such as an
/// ACP v2 host's `session/close`: held before the cancel, the work the
/// cancel and the stops end starts no turn after the close. An unloaded
/// session is [`crate::ErrorCode::SessionNotLoaded`]; a daemon from before
/// this method answers [`crate::ErrorCode::MethodNotFound`].
pub const SESSION_BACKGROUND_HOLD: &str = "rho/session/background/hold";

/// List the background work of every loaded session that has some, as each
/// session's last [`super::SessionEvent::Background`] did, without
/// attaching to any. Work runs on after the turn that started it ends, so
/// a session whose job is no longer in progress may still list some; a
/// client that shows sessions from [`super::JOB_LIST`] reads this to tell
/// one that is done from one whose work still runs. Reissue to refresh. A
/// daemon from before this method answers [`crate::ErrorCode::MethodNotFound`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): list each session's background work as a `background` field of `JobLive` and remove `rho/session/background/list`.
///
/// `JobLive` is not `#[non_exhaustive]`, so a field is a major change.
pub const SESSION_BACKGROUND_LIST: &str = "rho/session/background/list";

/// List the background work a session ran that has ended, loaded or not:
/// how each piece ended, and when. The daemon keeps each session's ended
/// work across its unloads and its restarts, so a client that was away
/// while the work started and ended still learns of it. The newest
/// [`SessionBackgroundEndedResponse::limit`] are kept; the answer counts
/// the older ones dropped. What still runs is not listed here: an attach,
/// [`super::SessionEvent::Background`] and [`SESSION_BACKGROUND_LIST`]
/// tell it. A session the daemon never saw run background work, or does
/// not know, lists none. Work only a session run outside the daemon
/// started, as by a TUI without one, is not kept. A daemon that does not
/// name [`super::DaemonFeature::EndedBackground`] answers
/// [`crate::ErrorCode::MethodNotFound`].
pub const SESSION_BACKGROUND_ENDED: &str = "rho/session/background/ended";

/// Params of [`SESSION_BACKGROUND_ENDED`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionBackgroundEndedParams {
    pub session: SessionId,
}

impl SessionBackgroundEndedParams {
    pub fn new(session: SessionId) -> Self {
        Self { session }
    }
}

/// Result of [`SESSION_BACKGROUND_ENDED`]: a point-in-time read, not a
/// subscription.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionBackgroundEndedResponse {
    /// The session's ended work in the order the daemon saw it end, oldest
    /// first. Work whose end the daemon missed
    /// ([`BackgroundStatus::Lost`]) comes where the daemon found it gone.
    /// A piece the session's model has yet to be given the result of is
    /// listed here and in the session's background work both.
    pub work: Vec<EndedBackgroundWork>,
    /// How many older pieces the daemon dropped to keep at most `limit`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dropped: u64,
    /// How many ended pieces the daemon keeps per session.
    pub limit: u32,
}

impl SessionBackgroundEndedResponse {
    pub fn new(work: Vec<EndedBackgroundWork>, dropped: u64, limit: u32) -> Self {
        Self {
            work,
            dropped,
            limit,
        }
    }
}

fn is_zero(count: &u64) -> bool {
    *count == 0
}

/// One piece of a session's ended background work: as the session's
/// background work listed it last, and when it ran.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct EndedBackgroundWork {
    /// Never [`BackgroundStatus::Running`].
    #[serde(flatten)]
    pub work: BackgroundWork,
    /// A process's short name from the agent, not its command ([`BackgroundWork::title`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_title: Option<String>,
    /// Unix time, in seconds, when the daemon first saw it: as it started,
    /// unless it started and ended between two of the daemon's looks.
    pub started_at: u64,
    /// Unix time, in seconds, when the daemon saw it end. Absent for
    /// [`BackgroundStatus::Lost`] work, whose end it never saw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<u64>,
}

impl EndedBackgroundWork {
    pub fn new(work: BackgroundWork, started_at: u64, ended_at: Option<u64>) -> Self {
        Self {
            work,
            process_title: None,
            started_at,
            ended_at,
        }
    }
}

/// Params of [`SESSION_BACKGROUND_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionBackgroundListParams {}

/// Result of [`SESSION_BACKGROUND_LIST`]: a point-in-time read, not a
/// subscription.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionBackgroundListResponse {
    /// Each loaded session with background work, by session id. A session
    /// absent here has none, or is not loaded. A subagent's session lists
    /// none while its run is under way; the run is a
    /// [`BackgroundItem::Subagent`] of its parent's.
    pub sessions: Vec<SessionBackground>,
}

/// One loaded session's background work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionBackground {
    pub session: SessionId,
    /// What still runs, and what ended whose result the session's model has
    /// not been given, as [`super::SessionEvent::Background`] lists it;
    /// never empty. [`BackgroundStatus::is_running`] tells which runs.
    pub work: Vec<BackgroundWork>,
}

/// What a [`SESSION_BACKGROUND_LIST`] answer carries: each loaded
/// session's background work, its process names and which items it waits on.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add awaited and process_title to BackgroundWork and remove SessionBackgroundListAnswer, ListedSessionBackground, ListedBackgroundWork, SessionBackgroundListAnswered and Service::answer_session_background_list.
///
/// `BackgroundWork`, `SessionBackground` and
/// `SessionBackgroundListResponse` have only public fields and are not
/// `#[non_exhaustive]`, so a field is a major change. Until then this type
/// is `SessionBackgroundListResponse` with what `BackgroundWork` cannot
/// take beside each item, and the schema publishes
/// [`SESSION_BACKGROUND_LIST`]'s result as it. A client that reads only
/// `SessionBackgroundListResponse` ignores the rest; one that reads this
/// type asks with [`super::SessionBackgroundListAnswered`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionBackgroundListAnswer {
    /// Each loaded session with background work, by session id. A session
    /// absent here has none, or is not loaded. A subagent's session lists
    /// none while its run is under way; the run is a
    /// [`BackgroundItem::Subagent`] of its parent's.
    pub sessions: Vec<ListedSessionBackground>,
}

impl SessionBackgroundListAnswer {
    /// The answer listing `sessions`: the way to build it until the next
    /// major.
    pub fn new(sessions: Vec<ListedSessionBackground>) -> Self {
        Self { sessions }
    }
}

/// The answer of a daemon that does not say which work is awaited.
impl From<SessionBackgroundListResponse> for SessionBackgroundListAnswer {
    fn from(response: SessionBackgroundListResponse) -> Self {
        let sessions = response.sessions.into_iter().map(|listed| {
            let work = listed.work.into_iter();
            let work = work.map(|work| ListedBackgroundWork::new(work, /*awaited*/ None));
            ListedSessionBackground::new(listed.session, work.collect())
        });
        Self::new(sessions.collect())
    }
}

/// One loaded session's background work, in a
/// [`SessionBackgroundListAnswer`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add awaited and process_title to BackgroundWork and remove SessionBackgroundListAnswer, ListedSessionBackground, ListedBackgroundWork, SessionBackgroundListAnswered and Service::answer_session_background_list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ListedSessionBackground {
    pub session: SessionId,
    /// What still runs, and what ended whose result the session's model has
    /// not been given, as [`super::SessionEvent::Background`] lists it;
    /// never empty. [`BackgroundStatus::is_running`] tells which runs.
    pub work: Vec<ListedBackgroundWork>,
}

impl ListedSessionBackground {
    /// `session`'s `work`: the way to build it until the next major.
    pub fn new(session: SessionId, work: Vec<ListedBackgroundWork>) -> Self {
        Self { session, work }
    }
}

/// One piece of a session's background work, [`BackgroundWork`] flat, with
/// its optional process name and whether the session waits on it.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add awaited and process_title to BackgroundWork and remove SessionBackgroundListAnswer, ListedSessionBackground, ListedBackgroundWork, SessionBackgroundListAnswered and Service::answer_session_background_list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ListedBackgroundWork {
    #[serde(flatten)]
    pub work: BackgroundWork,
    /// A process's short name from the agent, not its command ([`BackgroundWork::title`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_title: Option<String>,
    /// Whether the session waits on it between turns: once it finishes,
    /// the daemon or the session's host starts a turn that gives the model
    /// its result, so while it runs the session does not settle
    /// ([`super::SessionActivity`]), unless its results are held
    /// ([`SESSION_BACKGROUND_HOLD`]). A process started as a service is
    /// never awaited: it neither wakes the session nor holds a turn open.
    /// Nor is the work of a session whose prompts hold until their work
    /// finishes ([`super::IdleWake::Never`]), which waits on nothing
    /// between turns. Tasks and workflow runs are, and subagents the
    /// daemon's turns deliver. So a client that shows sessions from the
    /// job list tells one whose work it waits on from one that only keeps
    /// a server running. Absent when the daemon can't tell, as one that
    /// predates it, which a client reads as not knowing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaited: Option<bool>,
}

impl ListedBackgroundWork {
    /// `work`, awaited as `awaited` says when the daemon knows.
    pub fn new(work: BackgroundWork, awaited: Option<bool>) -> Self {
        Self {
            work,
            awaited,
            process_title: None,
        }
    }
}

/// Params of [`SESSION_BACKGROUND_STOP`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionBackgroundStopParams {
    pub session: SessionId,
    pub work: BackgroundItem,
}

/// Result of [`SESSION_BACKGROUND_STOP`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionBackgroundStopResponse {}

/// Params of [`SESSION_BACKGROUND_HOLD`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionBackgroundHoldParams {
    pub session: SessionId,
}

/// Result of [`SESSION_BACKGROUND_HOLD`]: the session's results wait for
/// its next turn.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionBackgroundHoldResponse {}

/// One piece of a session's background work, as
/// [`super::SessionEvent::Background`] lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackgroundWork {
    pub item: BackgroundItem,
    /// What it shows as: a process's command line, a workflow's name, a
    /// subagent's title.
    pub title: String,
    pub status: BackgroundStatus,
    /// A process's exit code, once it exited with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

/// What a piece of background work is, and the id the session names it by.
/// Protocol minors may add kinds.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum BackgroundItem {
    /// A process the session's `process` tool started, by its
    /// [`super::SessionProcess::id`].
    Process { id: String },
    /// A workflow run the session started.
    Workflow { run: String },
    /// A subagent the daemon runs for the session, by its run id.
    Subagent {
        run: String,
        /// The subagent's own session, once it opened one. A run on Claude
        /// Code or Antigravity keeps that runtime's own conversation and is
        /// recorded under a session of its own: observing it replays what
        /// the run showed, and nothing can prompt, fork or resume it. A
        /// daemon before 3.10 gives such a run none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<SessionId>,
    },
    /// A kind a newer daemon sends.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// A subagent as a client follows it: its run, as
/// [`BackgroundItem::Subagent`] names it, and its own session, which
/// [`super::SESSION_OBSERVE`] follows: the Rho session a Rho run writes, or
/// the one a run on Claude Code or Antigravity is recorded under.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SubagentRef {
    pub run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// What the run showed as when the `agent` call that started it
    /// finished: its title, or until it had one the first line of its task
    /// that has text, as plain text (see [`super::ChildInfo::title`]).
    /// Later titles do not change it. Present only on a finished
    /// `agent` call's [`super::ToolContent::Subagent`]: absent on a
    /// question's ([`super::InputRequest::subagent`]) and any other
    /// reference, for a blank task, and from a daemon before 3.10, which
    /// still sends the reference without it. So match a question to its
    /// subagent's call by `run`, not by comparing whole references.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl SubagentRef {
    pub fn new(run: impl Into<String>, session: Option<SessionId>) -> Self {
        Self {
            run: run.into(),
            session,
            title: None,
        }
    }

    /// The same reference, showing as `title`.
    pub fn titled(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }
}

/// Where a piece of background work is. Protocol minors may add statuses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum BackgroundStatus {
    Running,
    /// It finished by itself: a process exited, with any code; a workflow or
    /// subagent succeeded.
    Completed,
    /// It failed, timed out, or never started.
    Failed,
    /// Someone stopped it.
    Cancelled,
    /// It ended out of the daemon's sight, so how is unknown: the daemon
    /// stopped or died while it ran, or lost track of it. Only
    /// [`SESSION_BACKGROUND_ENDED`] lists it.
    Lost,
    /// A status a newer daemon sends.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl BackgroundStatus {
    /// Whether the work still runs. A status this crate does not know
    /// counts as running, so unknown work never looks finished.
    pub fn is_running(self) -> bool {
        match self {
            Self::Completed | Self::Failed | Self::Cancelled | Self::Lost => false,
            Self::Running | Self::Unknown => true,
        }
    }
}
