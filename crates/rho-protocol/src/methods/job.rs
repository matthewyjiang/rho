//! Jobs: every unit of agent work the daemon knows, including the ones an
//! earlier daemon ran. A session's turns are a job, and so is each subagent
//! run a session starts; workflow runs become jobs in a later protocol minor
//! (#1658).

use std::{
    fmt,
    path::{Path, PathBuf},
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{InputRequest, ModelRef, SessionActivity, SessionId};

/// List every job the daemon knows, and with [`JobListQuery::following`]
/// subscribe this connection to [`JOB_CHANGED`].
pub const JOB_LIST: &str = "rho/job/list";
/// Notification: jobs a following [`JOB_LIST`] answered this connection
/// with, or would now answer it with, changed.
pub const JOB_CHANGED: &str = "rho/job/changed";

/// A job's id. Opaque to clients: send back the string the daemon gave.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct JobId(String);

impl JobId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// What a job runs. Protocol minors may add kinds.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): remove JobKind::Subagent and JobSummary::run; every child is a Session job that JobSummary::child describes.
///
/// A subagent run became a session of its own in 3.10, but clients key off
/// [`JobKind::Subagent`], so a minor keeps it. Read what a job is to its
/// parent from [`JobSummary::child`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum JobKind {
    /// The turns of a session the daemon hosts; see [`super::SESSION_NEW`].
    Session,
    /// One subagent run, started by the session or workflow job that is its
    /// [`JobSummary::parent`].
    Subagent,
    /// One drive of a workflow run, started by the session job that is its
    /// [`JobSummary::parent`]; the run's agent nodes are its child
    /// [`JobKind::Subagent`] jobs.
    Workflow,
    /// A kind a newer daemon sends that this crate does not know. Reading it
    /// leniently keeps the rest of the job list usable; daemons never send
    /// it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Where a job is. A session job's state is that of its current or last
/// turn; a subagent job's is that of its one run.
/// Protocol minors may add states.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum JobState {
    /// Created; no turn has started.
    Idle,
    /// A subagent run, or the turn of a session another job started
    /// ([`super::SessionNewParams::parent`]), waiting for capacity;
    /// [`JobSummary::queue`] says where it stands.
    Queued,
    Running,
    /// The turn waits for an approval, a plan approval, or a question to be
    /// answered with [`super::SESSION_ANSWER`]. Nothing is denied because no
    /// client is attached; the wait ends with an answer, a cancel, or a
    /// timeout the user configured ([`super::InputTimeout`]).
    WaitingForInput,
    Completed,
    /// The turn failed; [`JobSummary::error`] says why.
    Failed,
    Cancelled,
    /// The turn ran past the limit its prompt set and was cancelled;
    /// [`crate::TurnOutcome::TimedOut`] says the limit.
    TimedOut,
    /// The daemon stopped, or died, before the turn ended.
    Interrupted,
    /// A state a newer daemon sends that this crate does not know. Reading
    /// it leniently keeps the rest of the job list usable; daemons never
    /// send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl JobState {
    /// Whether a turn is under way in this state: running, queued, or
    /// waiting for input.
    pub const fn in_progress(self) -> bool {
        matches!(self, Self::Running | Self::Queued | Self::WaitingForInput)
    }

    /// Whether the turn or run ended: completed, failed, cancelled, timed
    /// out, or interrupted.
    pub const fn ended(self) -> bool {
        match self {
            Self::Completed
            | Self::Failed
            | Self::Cancelled
            | Self::TimedOut
            | Self::Interrupted => true,
            Self::Idle | Self::Queued | Self::Running | Self::WaitingForInput | Self::Unknown => {
                false
            }
        }
    }
}

/// Who is behind a session's turn, as [`JobSummary::prompted_by`] says: who
/// waits on what it answers. Protocol minors may add kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PromptedBy {
    /// A person, through a client of theirs on any device
    /// ([`super::ClientRole::Frontend`]): they prompted the turn, steered
    /// it, answered a request of it or acted on a surface it shows, whoever
    /// started it, or did so between turns and this one takes it. Also a
    /// turn that leaves nothing running of the work a person was waiting
    /// on: the one that gives them the result.
    Person,
    /// Another agent alone: a session, of this machine or a linked one,
    /// that prompted the turn, or whose turn's end, question or answer woke
    /// this session; or an agent outside any session, as an MCP client of
    /// `rho mcp serve` is. Also a turn woken to hear that a question the
    /// session asked timed out.
    Agent,
    /// Rho, which started the turn for what happened outside the session's
    /// turns: a process, subagent or workflow run of the session's own that
    /// finished, or news of a pull request it watches.
    Rho,
    /// A kind a newer daemon sends that this crate does not know: read it
    /// as a daemon that does not say.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// One job, as [`JOB_LIST`] reports it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobSummary {
    pub id: JobId,
    pub kind: JobKind,
    pub state: JobState,
    /// The workspace the job runs in.
    pub workspace: PathBuf,
    /// The job that started this one; `None` for a job a client started. On
    /// the [`JobKind::Session`] job of a finished subagent's session that a
    /// client prompted, the job that started the subagent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<JobId>,
    /// The session of another machine that started this one's session, for
    /// a [`JobKind::Session`] job a linked machine started through session
    /// control ([`super::SessionNewQuery::started_by`]); `parent` is then
    /// `None`. Absent for every other job.
    ///
    /// NEXT_MAJOR(rho-protocol): make JobSummary::parent a SessionAddress and remove parent_address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_address: Option<super::SessionAddress>,
    /// The linked machine that started this one's session with no session
    /// of its own, for a [`JobKind::Session`] job an outside agent there
    /// started through session control
    /// ([`super::SessionNewQuery::started_by_machine`]); `parent` and
    /// `parent_address` are then `None`. Absent for every other job.
    ///
    /// NEXT_MAJOR(rho-protocol): name a job's starter with one field that is a job, a session address or a machine, and remove started_by_machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by_machine: Option<super::MachineStarter>,
    /// What the turn under way, or the last one, of a
    /// [`JobKind::Session`] job may do through session control: what the
    /// request that started the turn asked for, held to `grant_limit`, at
    /// the session's own depth; before the first turn, what the session
    /// opened with. Absent for a
    /// turn without limits, as a person's own are, and for other jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<super::SessionGrant>,
    /// The most `grant` may be, for a session that opened under a limit, as
    /// one an agent starts through session control does: the grant it
    /// opened with. The daemon holds every later grant to it, whoever
    /// prompts the session: its `depth`, whatever the prompt names, and no
    /// wider `access` or `workspaces`. Absent for a session that opened
    /// without a limit, as a person's own does, which runs at depth 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_limit: Option<super::SessionGrant>,
    /// The Rho session the job writes. A subagent run on another runtime
    /// (Claude Code, Antigravity) keeps that runtime's own conversation and
    /// is recorded under a session of its own, which observing replays and
    /// nothing can prompt, fork or resume; a daemon before 3.10 leaves it
    /// `None` for such a run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// The id of the subagent run a [`JobKind::Subagent`] job follows. For
    /// a run a session started, it names the run's artifact directory
    /// under the daemon's rho home. Goes at the next major with
    /// [`JobKind::Subagent`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// The workflow run a [`JobKind::Workflow`] job drives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_run: Option<String>,
    /// Whether the result of a [`JobKind::Workflow`] job's run has yet to
    /// reach the session that started it. A run's result is pending once
    /// its drive ends, until the daemon gives the session the result in a
    /// turn, at once when the session is idle. `false` for other jobs, and
    /// for a run whose session the daemon has not loaded.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub result_pending: bool,
    /// Unix time, in seconds, when the job was created.
    pub created_at: u64,
    /// Unix time, in seconds, of the job's last state change.
    pub updated_at: u64,
    /// Why the job failed, when its state is [`JobState::Failed`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Where the job waits for capacity, when its state is
    /// [`JobState::Queued`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<QueuePlace>,
    /// What the daemon follows of the job right now. Present for a
    /// [`JobKind::Session`] job whose session the daemon has loaded, and
    /// for a [`JobKind::Subagent`] job whose run is under way and has
    /// opened its session; absent for every other job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<JobLive>,
    /// The git worktree the job works in, which holds `workspace`: a
    /// [`JobKind::Session`] job's session opened with
    /// [`super::SessionNewParams::worktree`], or a [`JobKind::Subagent`]
    /// job's run started in a worktree of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<super::SessionWorktree>,
    /// Whether a [`JobKind::Session`] job's `worktree` is stale: still on
    /// disk, neither its session loaded nor a job in it under way, and no
    /// change to this job for 14 days. A subagent run's never is: the
    /// daemon cleans it up as a worktree no session owns. The daemon's
    /// daily pass removes one that is clean and merged
    /// ([`super::WORKTREE_PRUNE`]), so a stale one almost always holds
    /// uncommitted or unmerged work, and stays until a person merges or
    /// removes it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree_stale: bool,
    /// What the job is to the job that started it ([`Self::parent`]):
    /// absent for a job with no parent, and for a workflow run's drive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child: Option<ChildInfo>,
    /// When a [`JobKind::Session`] job's last turn ended and a person last
    /// saw its session since, which say whether it is Done
    /// ([`super::SessionSeen::ended_unseen`]); empty for other jobs, and
    /// from a daemon that does not name
    /// [`super::DaemonFeature::SessionSeen`].
    #[serde(flatten)]
    pub seen: super::SessionSeen,
    /// Who is behind the turn under way, or the last one, of a
    /// [`JobKind::Session`] job. It may become [`PromptedBy::Person`] while
    /// the turn runs and as it ends, so read it with the end. The turn that
    /// continues one a restart interrupted keeps that one's. Absent before
    /// the first turn, for a turn an earlier daemon ran, for other jobs,
    /// and from a daemon that does not name
    /// [`super::DaemonFeature::PromptedBy`], which says nothing of who
    /// prompted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompted_by: Option<PromptedBy>,
    /// What waits for a person on the surfaces of a [`JobKind::Session`]
    /// job's session, whatever the job's state: a session whose turn ended
    /// may still show questions. Absent while nothing does, for other jobs,
    /// and from a daemon of an earlier minor. Not a request that holds a
    /// turn ([`Self::waits_on_person`]): a client may prompt, snooze or
    /// delete the session all the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<JobWaiting>,
    /// The agent the session of a [`JobKind::Session`] job runs as, by id,
    /// whoever started it: as it last opened or an `/agent:` rebind moved
    /// it. A started session's is its [`ChildInfo::agent`] too. Absent for
    /// other jobs, for a job an earlier daemon recorded until its session
    /// reopens, and from a daemon of an earlier minor: a client reads a
    /// session's from [`super::SESSION_LIST_DETAILED`] then.
    ///
    /// NEXT_MAJOR(rho-protocol): name every job's agent, engine and title on JobSummary and remove them from ChildInfo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// What runs the session's turns, known whenever [`Self::agent`] is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<super::AgentRuntime>,
    /// What the session of a [`JobKind::Session`] job shows as, whoever
    /// started it, by the rules of a started session's
    /// [`ChildInfo::title`]: it stays once the session unloads or the
    /// daemon restarts, unlike [`JobLive::title`]. Absent until the
    /// session's first prompt, for a session whose prompt has no text, and
    /// where [`Self::agent`] says a daemon does not know or send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The Discord channel the session of a [`JobKind::Session`] job answers
    /// in as the machine's bot, by id ([`super::BotChannel::id`]), also once
    /// another session has taken its place; absent for any other job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_channel: Option<String>,
}

/// What waits for a person on a session's surfaces, as
/// [`JobSummary::waiting`] says: the parts its agent marked as waiting, and
/// each `ui` call that waits for an action on a surface with none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct JobWaiting {
    /// How many wait; never 0. One a person acted on does not count from
    /// then on, and counts again if the turn that took the action ends with
    /// it still there.
    pub count: u32,
    /// Unix time, in milliseconds, when one last began to wait that had not
    /// before. For one session it only goes up, also when the daemon's
    /// clock is set back, and it stays when a surface is written again, one
    /// counts again, or the daemon restarts: a client that alerts a person
    /// does so once for each value.
    pub newest_at_ms: u64,
}

impl JobWaiting {
    /// `count` wait, the newest since `newest_at_ms`.
    pub fn new(count: u32, newest_at_ms: u64) -> Self {
        Self {
            count,
            newest_at_ms,
        }
    }
}

/// What a job is to the job that started it, as [`JobSummary::child`]
/// says: one description for every child, whatever its [`JobKind`], with
/// what a row for it shows without opening it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ChildInfo {
    pub role: ChildRole,
    /// The agent the child runs as, by id, as
    /// [`super::SessionNewParams::agent`] takes it: a subagent's as its run
    /// started, a started session's as it last opened or an `/agent:`
    /// rebind moved it, as is that of a subagent's session a client
    /// prompted. Absent when the daemon does not know it, as for a
    /// job an earlier daemon recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// What runs the child's turns, known whenever [`Self::agent`] is: rho's
    /// own loop, or an agent of another runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<super::AgentRuntime>,
    /// What the child shows as. A subagent's or workflow node's is its
    /// task, as its run is titled; from the moment it queues until then,
    /// the first line of its task that has text, as plain text, which
    /// stays if the run is never titled. A started session's is its title,
    /// as it was last titled or renamed through the daemon; from its first
    /// prompt until then, the first line of that prompt the same way,
    /// which stays if it is never titled. Plain text means Markdown left
    /// out (heading markers, emphasis, code backticks, link syntax), on
    /// one line, cut at a word to 80 characters with an ellipsis. Kept
    /// once the child ends, unloads or the daemon restarts, unlike
    /// [`JobLive::title`]. The job of a subagent's session a client
    /// prompted has its session's title, as a started session's does.
    /// Absent until a started session's first prompt,
    /// and for a child whose task or prompt has no text. A child an
    /// earlier daemon recorded has none: a started session's until it
    /// reopens or the daemon renames it, a subagent's for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl ChildInfo {
    /// A child of `role` whose agent and title are not known.
    pub fn new(role: ChildRole) -> Self {
        Self {
            role,
            agent: None,
            engine: None,
            title: None,
        }
    }

    /// The child, shown as `title`.
    pub fn titled(self, title: impl Into<String>) -> Self {
        Self {
            title: Some(title.into()),
            ..self
        }
    }

    /// The child, running as `agent` on `engine`: the two are known
    /// together.
    pub fn running_as(self, agent: impl Into<String>, engine: super::AgentRuntime) -> Self {
        Self {
            agent: Some(agent.into()),
            engine: Some(engine),
            ..self
        }
    }
}

/// How a child job came to be, which says how it lives. Protocol minors may
/// add roles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ChildRole {
    /// A subagent the `agent` tool of its parent, a session or another
    /// subagent, started: its result returns into the turn that started it,
    /// nobody attends it, and its session is owned, deleted with the
    /// parent's ([`super::SESSION_OWNED`] lists it). Also the
    /// [`JobKind::Session`] job of that session once a client prompted it:
    /// its turns answer whoever prompts them, and its parent is told
    /// nothing of them. The run keeps its own job.
    Delegated,
    /// A session its parent session started with session control, the
    /// `sessions` tool: kept and listed on its own, it can be prompted
    /// again, and its parent is told when a turn it started ends.
    Started,
    /// An agent node of the workflow run its parent drives. Its session
    /// belongs to the workflow run, so no session owns it and
    /// [`super::SESSION_OWNED`] never lists it.
    WorkflowNode,
    /// A child its parent's agent runtime started on its own, as Claude Code
    /// starts a subagent with its Task tool in a session that runs on Claude
    /// Code. Rho did not start it and its conversation is the runtime's, so
    /// it cannot be prompted, forked or resumed, a client only follows it,
    /// and [`super::SESSION_OWNED`] never lists it.
    Runtime,
    /// A role a newer daemon sends that this crate does not know. Reading
    /// it leniently keeps the rest of the job list usable; daemons never
    /// send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl JobSummary {
    /// The project the job works for: for a session or subagent run in a
    /// worktree, the workspace the worktree was added from; else its
    /// `workspace`.
    pub fn project(&self) -> &Path {
        self.worktree
            .as_ref()
            .map_or(&self.workspace, |worktree| &worktree.origin)
    }

    /// Whether the job is finished: its turn or run ended, and no result of
    /// it is still owed to a session ([`Self::result_pending`]). A session
    /// job that starts another turn is no longer finished.
    /// [`FinishedJobs::Omit`] leaves finished jobs out.
    pub fn finished(&self) -> bool {
        self.state.ended() && !self.result_pending
    }

    /// Whether the job waits on a person: an open request of
    /// [`JobLive::inputs`] is theirs ([`InputRequest::for_person`]), or the
    /// job waits for input and lists no request, as from a daemon that
    /// predates the list. A question the daemon gave a session
    /// ([`InputRequest::held_by`]) is not.
    pub fn waits_on_person(&self) -> bool {
        let inputs = self.live.as_ref().map_or(&[][..], |live| &live.inputs);
        inputs.iter().any(InputRequest::for_person)
            || (self.state == JobState::WaitingForInput && inputs.is_empty())
    }
}

/// What the daemon follows of a job whose session's events it streams: the
/// last its stream said of each. A client lists jobs to show these without
/// attaching to every session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobLive {
    /// The session's title, once it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The model the session runs on.
    pub model: ModelRef,
    /// How long the turn under way has run, in milliseconds; absent while
    /// none is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_elapsed_ms: Option<u64>,
    /// The session's context use and spend, as its last
    /// [`super::SessionEvent::Usage`] said; absent before the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<JobUsage>,
    /// Whether the session is settled, as its last
    /// [`super::SessionEvent::Activity`] said. A job whose turn ended while
    /// this is active has more to come: background work it waits on, or a
    /// message about to run. Absent for a subagent
    /// run, and from a daemon that does not send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<SessionActivity>,
    /// The input requests open on the session, oldest first, each answered
    /// with [`super::SESSION_ANSWER`]: the turn's own, which put the job in
    /// [`JobState::WaitingForInput`], and its subagents' questions, which
    /// do not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<InputRequest>,
}

/// A session's context use and spend, as [`super::SessionEvent::Usage`]
/// reports them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobUsage {
    pub used_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_tokens: Option<u64>,
    /// The session's whole spend so far in millionths of a US dollar.
    /// Absent while no request has a price, and for a subagent run, whose
    /// spend its parent session's counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd_micros: Option<u64>,
}

/// Where a queued job waits: the budget it waits on, that budget's limit,
/// and its place in the budget's queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct QueuePlace {
    pub budget: Budget,
    /// How many runs the budget lets run at once.
    pub limit: u32,
    /// 1 for the job that starts when the next slot frees.
    pub position: u32,
}

/// A concurrency budget jobs wait on, named for the setting that sizes it.
/// Protocol minors may add budgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Budget {
    /// Every subagent run of every session the daemon hosts:
    /// `behavior.agent_concurrency` in the daemon's config.
    AgentConcurrency,
    /// Claude-cli subagent runs, nested under [`Self::AgentConcurrency`]:
    /// `RHO_CLAUDE_AGENT_CONCURRENCY` in the daemon's environment.
    ClaudeAgentConcurrency,
    /// A budget a newer daemon sends that this crate does not know. Reading
    /// it leniently keeps the rest of the job list usable; daemons never
    /// send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`JOB_LIST`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobListParams {}

/// Params of [`JOB_LIST`] as the daemon reads them: [`JobListParams`] and
/// whether to follow the list. Send it with
/// [`crate::methods::JobListQueried`]. A daemon without
/// [`super::DaemonFeature::JobChanges`] ignores every field and answers
/// every job once.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add follow, finished, counts_turn_time and sessions to JobListParams and remove JobListQuery and JobListQueried.
///
/// [`JobListParams`] is a public struct with no private field, so a minor
/// cannot add fields to it; until the major, send this through
/// [`crate::methods::JobListQueried`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct JobListQuery {
    #[serde(flatten)]
    pub params: JobListParams,
    /// Subscribe this connection to [`JOB_CHANGED`] for the jobs the
    /// answer lists, replacing an earlier follow, until the connection
    /// ends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow: bool,
    /// Whether to list finished jobs ([`JobSummary::finished`]). Absent
    /// means [`FinishedJobs::Include`] for a list read once, and
    /// [`FinishedJobs::Omit`] for one followed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished: Option<FinishedJobs>,
    /// Whether the client counts the time of running turns itself, from
    /// each [`JobLive::turn_elapsed_ms`] it receives. A job whose
    /// `turn_elapsed_ms` only grew with the time that passed is then no
    /// change, and goes out in no [`JOB_CHANGED`] until something else of
    /// it changes. A turn that starts, ends or starts over still is one,
    /// and so is a running turn after the daemon's machine slept. The
    /// client's clock may stop while its machine sleeps, so a client that
    /// slept follows the list again. Read only with `follow`. Absent means
    /// false: a running turn's job is sent about every half second.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub counts_turn_time: bool,
    /// List only the jobs that write one of these sessions; empty for every
    /// job. Not read with `follow`. An older daemon lists every job, so look
    /// for the session's own in the answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<SessionId>,
}

impl JobListQuery {
    /// A query that follows the list, listing finished jobs as `finished`
    /// says.
    pub fn following(finished: FinishedJobs) -> Self {
        Self {
            params: JobListParams {},
            follow: true,
            finished: Some(finished),
            counts_turn_time: false,
            sessions: Vec::new(),
        }
    }

    /// This query, for a client that counts the time of running turns
    /// itself ([`Self::counts_turn_time`]).
    pub fn counting_turn_time(mut self) -> Self {
        self.counts_turn_time = true;
        self
    }

    /// A query that reads the list once, listing finished jobs as
    /// `finished` says.
    pub fn once(finished: FinishedJobs) -> Self {
        Self {
            params: JobListParams {},
            follow: false,
            finished: Some(finished),
            counts_turn_time: false,
            sessions: Vec::new(),
        }
    }

    /// A query that reads the jobs that write one of `sessions` once.
    pub fn of_sessions(sessions: Vec<SessionId>) -> Self {
        Self {
            sessions,
            ..Self::once(FinishedJobs::Include)
        }
    }

    /// The jobs of `list` that a query which doesn't follow lists.
    pub fn read_once(&self, list: JobListResponse) -> JobListResponse {
        let mut list = list.listed(self.finished_jobs());
        if !self.sessions.is_empty() {
            let asked =
                |job: &JobSummary| job.session.as_ref().map(|id| self.sessions.contains(id));
            list.jobs.retain(|job| asked(job) == Some(true));
        }
        list
    }

    /// What the query lists of finished jobs, its default applied.
    pub fn finished_jobs(&self) -> FinishedJobs {
        self.finished.unwrap_or(if self.follow {
            FinishedJobs::Omit
        } else {
            FinishedJobs::Include
        })
    }
}

/// Whether a job list carries finished jobs ([`JobSummary::finished`]).
/// Protocol minors may add choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FinishedJobs {
    /// Every job the daemon keeps, finished or not.
    Include,
    /// Only jobs that are not finished. A followed job that finishes is
    /// sent once more, finished, in [`JobChangedParams::jobs`], then no
    /// more until it starts again.
    Omit,
}

impl FinishedJobs {
    /// Whether a list of this choice carries `job`.
    pub fn lists(self, job: &JobSummary) -> bool {
        match self {
            Self::Include => true,
            Self::Omit => !job.finished(),
        }
    }
}

/// Result of [`JOB_LIST`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JobListResponse {
    /// Every job the query lists, oldest first.
    pub jobs: Vec<JobSummary>,
}

impl JobListResponse {
    /// The jobs of this list that `finished` lists.
    pub fn listed(mut self, finished: FinishedJobs) -> Self {
        self.jobs.retain(|job| finished.lists(job));
        self
    }

    /// Applies a [`JOB_CHANGED`] to the list a following [`JOB_LIST`]
    /// answered: replaces or adds each changed job, keeping the list oldest
    /// first, then drops each removed one. A client that follows with
    /// [`FinishedJobs::Omit`] drops the finished jobs it has shown itself.
    /// A client that follows again on the same connection drops the
    /// notifications that arrive before its answer: they are the earlier
    /// follow's.
    pub fn apply(&mut self, changed: JobChangedParams) {
        let JobChangedParams { jobs, removed } = changed;
        for job in jobs {
            match self.jobs.iter_mut().find(|listed| listed.id == job.id) {
                Some(listed) => *listed = job,
                None => {
                    let at = self.jobs.partition_point(|listed| {
                        (listed.created_at, &listed.id) < (job.created_at, &job.id)
                    });
                    self.jobs.insert(at, job);
                }
            }
        }
        self.jobs.retain(|job| !removed.contains(&job.id));
    }
}

/// Params of [`JOB_CHANGED`]: what changed in the jobs the connection's
/// following [`JOB_LIST`] lists since its answer or the last notification.
/// The daemon sends one when a job is added, moves or is forgotten, about
/// every half second while a job's `live` state changes, and none when
/// nothing changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct JobChangedParams {
    /// Each job that is new or changed, whole. A job that is still under
    /// way changes as its [`JobLive::turn_elapsed_ms`] does, unless the
    /// client counts that time itself ([`JobListQuery::counts_turn_time`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jobs: Vec<JobSummary>,
    /// Each listed job the daemon no longer keeps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<JobId>,
}

impl JobChangedParams {
    pub fn new(jobs: Vec<JobSummary>, removed: Vec<JobId>) -> Self {
        Self { jobs, removed }
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty() && self.removed.is_empty()
    }
}

#[cfg(test)]
#[path = "jobs_tests.rs"]
mod tests;
