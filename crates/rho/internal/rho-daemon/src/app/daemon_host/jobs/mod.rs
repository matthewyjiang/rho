//! The daemon's job registry: every unit of agent work the daemon knows,
//! with its state, where it runs, and the session it writes.
//!
//! A job is the turns of a session the daemon hosts (see `sessions/`), a
//! workflow run one of those sessions drives, or a subagent run, whose
//! parent is the job of the session or workflow run that started it (see
//! `subagents.rs`).
//! A job's state moves only through the events in `state.rs`, and every
//! transition rewrites the job's durable record (see `store.rs`), so a
//! daemon that restarts lists the jobs its predecessor ran and marks the
//! ones it left unfinished as interrupted.
//!
//! A session's record is deleted with the session (see
//! `sessions/forget.rs`), and an ended subagent or workflow run's also once
//! it falls beyond the newest `retention::ENDED_RUNS_KEPT`. One a reopen
//! registered that nothing used before its session unloaded goes then
//! ([`Keeping::OnceUsed`]), and never had a record file.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::sessions::{KeyDigest, SavedOpening};
use rho_sessions::{
    app::{session_address::Addressed, subagent_pool::RunStarter},
    caller_context::CallerContext,
};
use rho_workflow::RunId;

mod registry;
mod retention;
mod state;
mod store;

pub(super) use registry::PeerHops;
pub(super) use registry::{
    AnswerRefused, Delivered, JobListing, JobRegistry, Moved, OwedAs, OwedWord, Owing, PersonWaits,
    Presence, RegisterError, Reporter, RestartWork, SessionJob, StartTurnError, StarterNotice,
    StoppedWord, TransitionError, UntoldEnd, Word, WordChange, WorkLeft,
};
pub(super) use registry::{Grace, Pushes, WaitingOnSurfaces};
pub(super) use registry::{HeldBy, QuestionState, SavedQuestion};
pub(super) use registry::{KeptReport, UntoldReport};
pub(super) use registry::{Left, WorkFacts};
pub(super) use state::{JobEvent, JobState, TurnEnd};
pub(super) use store::JobStore;

/// One job's identity: a UUID v4, as a string on the wire and as the name
/// of its record file. Only [`JobId::generate`] and [`JobId::parse`] make
/// one, so every id names a safe file.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(super) struct JobId(String);

/// A string that is not a job id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not a job id")]
pub(super) struct InvalidJobId;

impl JobId {
    /// A new, random id.
    pub(super) fn generate() -> Self {
        Self(uuid::Uuid::new_v4().hyphenated().to_string())
    }

    /// The id `value` names, in its canonical (lowercase, hyphenated) form.
    pub(super) fn parse(value: &str) -> Result<Self, InvalidJobId> {
        uuid::Uuid::parse_str(value)
            .map(|uuid| Self(uuid.hyphenated().to_string()))
            .map_err(|_| InvalidJobId)
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for JobId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl TryFrom<String> for JobId {
    type Error = InvalidJobId;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<JobId> for String {
    fn from(id: JobId) -> Self {
        id.0
    }
}

/// What a job runs, and what that run is known by. A record holds it
/// flattened: `kind` names the variant beside its fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum JobSubject {
    /// The turns of a session the daemon hosts, prompted one by one.
    Session { session: rho_sdk::SessionId },
    /// One subagent run, started by the session or workflow job that is its
    /// parent. `session` is the session it shows its events under: the Rho
    /// session a Rho run writes, or the one a run on Claude Code or
    /// Antigravity is recorded under, whose file holds its prompt and reply;
    /// `None` for such a run in a record an earlier daemon wrote.
    /// `run` is the run's id, which names its artifact directory; `None`
    /// in a record written before jobs kept it. `worktree` is the git
    /// worktree the run works in, for a run the `agent` tool started with
    /// `worktree: true`. A session job's worktree, which the daemon owns,
    /// prunes and restores, is the record's own; the daemon cleans up a
    /// run's as one no session owns. Stored as `run_worktree`: the subject
    /// is flattened into the record, whose `worktree` key would take it.
    /// `started_by` says whether Rho started the run or the agent runtime
    /// of its parent's session did; a record that lacks it is Rho's.
    Subagent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<rho_sdk::SessionId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
        #[serde(
            default,
            rename = "run_worktree",
            skip_serializing_if = "Option::is_none"
        )]
        worktree: Option<rho_protocol::SessionWorktree>,
        #[serde(default, skip_serializing_if = "RunStarter::is_rho")]
        started_by: RunStarter,
    },
    /// One drive of workflow run `workflow_run`, started by the session job
    /// that is its parent. The run's agent nodes are its subagent jobs.
    Workflow { workflow_run: RunId },
}

impl JobSubject {
    /// The session the job writes or is recorded under: a session job's,
    /// or a subagent run's. `None` for any other job.
    pub(super) fn session(&self) -> Option<&rho_sdk::SessionId> {
        match self {
            Self::Session { session }
            | Self::Subagent {
                session: Some(session),
                ..
            } => Some(session),
            Self::Subagent { session: None, .. } | Self::Workflow { .. } => None,
        }
    }
}

/// How a session job's turns get under way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Admission {
    /// At once, as a person's session's do.
    #[default]
    Immediate,
    /// Once they have a slot in the daemon-wide agent budget, which
    /// subagent runs share, as the turns of a session another session or a
    /// linked machine started do (#1714).
    SharedBudget,
}

/// What the daemon knows about one job, as its record file holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct JobRecord {
    pub(super) id: JobId,
    #[serde(flatten)]
    pub(super) subject: JobSubject,
    pub(super) state: JobState,
    /// The workspace the job runs in, canonicalized.
    pub(super) workspace: PathBuf,
    /// The job that started this one, such as a subagent run's parent; `None`
    /// for a job a client started.
    pub(super) parent: Option<JobId>,
    /// The starter when it has no job here: a session on a linked machine
    /// or one running in-process. `parent` is then `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) parent_address: Option<Addressed>,
    /// The linked machine that started a session job's session through
    /// session control with no session of its own, as an outside agent's
    /// call there did; `parent` and `parent_address` are then `None`.
    /// `None` for every other job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) started_by_machine: Option<rho_protocol::MachineStarter>,
    /// The session whose subagent's this session job's session is, for one
    /// a client opened again once the run ended: only what lists the job
    /// reads it. Not `parent`, which would give that session's job the
    /// questions, notices and marks of turns it didn't start. `None` for
    /// other sessions and jobs, and in a record an earlier daemon wrote
    /// until its session reopens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) subagent_of: Option<rho_sdk::SessionId>,
    /// What a session job's turn under way, or its last, may do through
    /// session control (#1780): the session's own depth and the scope the
    /// request that started the turn asked for, held to `grant_limit` (see
    /// [`Self::held`]); before the first turn, what the session opened
    /// with. The session's `RHO_SESSION_*` variables are written from it.
    /// Other jobs keep [`CallerContext::ROOT`].
    #[serde(default = "root_grant", skip_serializing_if = "CallerContext::is_root")]
    pub(super) grant: CallerContext,
    /// The grant a session that opened under a limit, as one an agent
    /// starts through session control does, opened with (#1796): its depth,
    /// where the session sits among the sessions that started it, and the
    /// most scope `grant` may ever have, no more than a session its
    /// parent's turn starts may have. Set once, when the session opens.
    /// `None` for a session that opened without a limit, as a person's
    /// does, which sits at depth 0 and each prompt scopes anew, and for
    /// other jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) grant_limit: Option<CallerContext>,
    /// How a session job's turns get under way; subagent and workflow jobs
    /// keep [`Admission::Immediate`], their runs taking capacity as
    /// `subagents.rs` says.
    #[serde(default, skip_serializing_if = "Admission::is_immediate")]
    pub(super) admission: Admission,
    /// Unix time, in seconds, when the job was created.
    pub(super) created_at: u64,
    /// Unix time, in seconds, of the job's last transition.
    pub(super) updated_at: u64,
    /// How the job's last turn ended, as the session's clients were told,
    /// so a later daemon that reopens the session tells them again (#1661).
    /// `None` while no turn has ended, for a turn the daemon's stop or death
    /// interrupted, and for jobs other than a session's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) outcome: Option<rho_protocol::TurnOutcome>,
    /// A session job's turn under way, or its last one, which `state` and
    /// `outcome` are of. `None` before the job's first turn and for jobs
    /// other than a session's. Kept in the record so a later daemon names
    /// the turn by the same id and still answers a prompt sent again with
    /// its key (#1777).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) turn: Option<TurnRecord>,
    /// The git worktree a session job's session works in, which the daemon
    /// added when the session opened (#1673); `workspace` is in it. `None`
    /// for a session in its own workspace and for other jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) worktree: Option<rho_protocol::SessionWorktree>,
    /// The repositories `worktree` was made of, by their place in it, for a
    /// folder of worktrees; empty for a single worktree. It tells the two
    /// apart, whose project files apply ([`rho_sessions::worktree::Made`]). What
    /// the folder holds now is only ever read from disk.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) worktree_repos: Vec<PathBuf>,
    /// The commit `worktree` had checked out when the daemon removed it, by
    /// its cleanup or as a person asked it to, which a reopen or read adds
    /// it back at. `None` while it is on disk, and for one a person removed
    /// without the daemon: the daemon never adds that back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) worktree_removed_at: Option<String>,
    /// Shared Git directory for restoring a child after its creating workspace goes away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) worktree_git_dir: Option<PathBuf>,
    /// The branch the removed `worktree` had checked out, which it is added
    /// back on. `None` for its own branch, `worktree.branch`, and while it
    /// is on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) worktree_branch: Option<String>,
    /// The worktrees `worktree` held when the daemon removed it, for one that
    /// is a folder of several; empty while it is on disk. Such a removal is
    /// only here, and that of a single worktree only in the three fields
    /// above, where an older daemon finds it. To an older daemon a folder
    /// recorded here is one a person removed, which it leaves alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) worktrees_removed: Vec<RemovedInFolder>,
    /// Whether the daemon's restart in place interrupted this session job's
    /// last turn, one that began and [`TurnRecord::continues_after_restart`], which
    /// the restarted daemon then continues (see
    /// `sessions/restart_resume.rs`). Only that interruption sets it; the
    /// job's next transition clears it, and so does every daemon start,
    /// which takes it (see [`JobRegistry::take_restart_interrupted`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) resume_after_restart: bool,
    /// A restart interrupted a turn that won't continue. Its starter can
    /// wake for the notice on the next daemon start only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) wake_starter_after_restart: bool,
    /// The agent the job runs as now, and what runs it: a subagent run's as
    /// it started, a session job's as its session last opened or an
    /// `/agent:` rebind moved it. `None` for a workflow's drive, and in a
    /// record an earlier daemon wrote until its session reopens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) agent: Option<JobAgent>,
    /// What the job shows as: a subagent run's title, once its status
    /// names it, and until then, from the moment the run queues, its
    /// task's placeholder (`title::placeholder`), which stays if the run
    /// is never titled; and a session job's session title, as it last
    /// opened, was titled or renamed, and until it is titled, from the
    /// moment its first prompt queues, that prompt's placeholder, which
    /// stays if it never is. `None` until a session's first prompt, for a
    /// run or session whose prompt has no placeholder, for a workflow's
    /// drive, and in a record an earlier daemon wrote: for good for a
    /// subagent run's, and until it reopens titled or is renamed for a
    /// session job's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) title: Option<String>,
    /// What a session that reports to its starter owes it between turns,
    /// kept here so a starter that loads later, after a daemon restart
    /// too, hears of it (see `sessions/peer_wake.rs`). `None` while it owes
    /// nothing, and for other sessions and jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) word: Option<OwedWord>,
    /// The reports a session job's session made to its starter that no turn
    /// of the starter took yet, oldest first (see `registry_reports.rs`).
    /// Empty for other sessions and jobs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) reports: Vec<KeptReport>,
    /// The session a session job's session reports to (see
    /// `app::starter_report`), as it last opened, kept so a later daemon
    /// knows whom to tell that it restarted (see
    /// `sessions/restart_notice.rs`). `None` for other sessions and jobs,
    /// and in a record an earlier daemon wrote until its session reopens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reports_to: Option<Addressed>,
    /// The questions a session that reports to its starter asked without
    /// waiting whose answers no turn took yet, oldest first (see
    /// `sessions/self_questions.rs`). Empty for other sessions and jobs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) questions: Vec<SavedQuestion>,
    /// The id a session job's session gives its next input request (see
    /// `sessions/inputs.rs`): one past the last it gave, on any load, so a
    /// reload never gives a request an id an earlier one had. Written
    /// before clients learn of a request; a write that fails is logged, as
    /// every record write is, and holds in memory only. 0 before the
    /// first, for other jobs, and in a record an earlier daemon wrote,
    /// whose ids it cannot know.
    #[serde(
        default = "first_input_request",
        skip_serializing_if = "is_first_input_request"
    )]
    pub(super) next_input_request: rho_protocol::InputRequestId,
    /// When a session job's last turn ended and a person last saw its
    /// session since (`rho/session/seen`), which say whether it is Done;
    /// empty for other jobs, and in a record an earlier daemon wrote until
    /// its next turn ends. See `registry_seen.rs`.
    #[serde(default, skip_serializing_if = "is_unseen")]
    pub(super) seen: rho_protocol::SessionSeen,
    /// When the last turn that was news ended, if no person saw the session
    /// since, kept while a later turn is under way; see `registry_seen.rs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) unseen_before_turn: Option<u64>,
    /// The turn that is about to end, or that was cancelled or cut short,
    /// told its person nothing; see `registry_seen.rs`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) told_nothing: bool,
    /// What a person still waits for from a session job's turns to come;
    /// see `registry_prompted.rs`. [`PersonWaits::No`] for other jobs.
    #[serde(default, skip_serializing_if = "PersonWaits::is_no")]
    pub(super) person_waits: PersonWaits,
    /// What waits for the person on the surfaces of a session job's session,
    /// and which of it they were pushed; empty for other jobs. See
    /// `registry_waiting.rs`.
    #[serde(default, skip_serializing_if = "WaitingOnSurfaces::is_empty")]
    pub(super) waiting: WaitingOnSurfaces,
    /// What says when a session job's session was finished; empty for other
    /// jobs. See `registry_finished.rs`.
    #[serde(default, skip_serializing_if = "WorkFacts::is_empty")]
    pub(super) work: WorkFacts,
    /// How many hops a session job's session sent each peer it converses
    /// with since a person last prompted either of them (see
    /// `sessions/peer_hops.rs`), kept so a restart does not start the
    /// count over. Empty for other sessions and jobs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) peer_hops: Vec<PeerHops>,
    /// What a session job's session last opened with that holds no secret,
    /// and the mode it was last in, from which the daemon reopens it with no
    /// client (see `sessions/unattended.rs`). `None` for other jobs, in a
    /// record an earlier daemon wrote until its session reopens, and for one
    /// this daemon cannot read, which costs the session nothing else.
    #[serde(
        default,
        deserialize_with = "SavedOpening::if_readable",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) opening: Option<SavedOpening>,
    /// Every turn that named a message of the session's queue which began
    /// (see [`TurnRecord::waited_as`]). A client that asks to remove one
    /// hears that it ran, however long ago, and does not send it again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) queue_ran: Vec<rho_protocol::TurnId>,
    /// Whether a session job's session is there, which decides whether
    /// clients are shown the job and the runs under it. Other jobs keep
    /// [`Presence::There`].
    #[serde(default, skip_serializing_if = "Presence::is_there")]
    pub(super) presence: Presence,
    /// Whether the record has a file. Never read from one: a record a file
    /// holds is kept.
    #[serde(skip)]
    pub(super) keeping: Keeping,
}

/// An agent a job runs as, by id, and what runs its turns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct JobAgent {
    pub(super) id: String,
    /// Read leniently: a runtime a later daemon recorded reads as unknown.
    pub(super) engine: rho_protocol::AgentRuntime,
}

/// Where a job's record lives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Keeping {
    /// In the store, so later daemons know the job.
    #[default]
    Stored,
    /// In this daemon's memory alone, as the job of a session opened
    /// without saving is, and the jobs it starts: a turn's outcome holds
    /// its answer, which must not reach disk.
    MemoryOnly,
    /// In memory until something is recorded on it or it starts a job, then
    /// [`Self::Stored`]; forgotten if its session unloads first. The job a
    /// reopen registers for a saved session no job ran: until then it holds
    /// nothing a later open needs.
    OnceUsed,
}

/// One turn of a session job, as its record keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct TurnRecord {
    pub(super) id: rho_protocol::TurnId,
    /// The turns its message waited in the queue as, this one included,
    /// until this one begins; none for a message that did not wait.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) waited_as: Vec<rho_protocol::TurnId>,
    /// The digest of the key the prompt that started the turn named, if it
    /// named one; never the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) key_digest: Option<KeyDigest>,
    /// Whether the turn began, as its prompt's request was answered (see
    /// `sessions::turn::PromptStart`), or, for a turn that continues one a
    /// restart interrupted, as it started. A turn that did not begin ran
    /// nothing, so a prompt sent again with its key starts a turn.
    #[serde(default)]
    pub(super) began: bool,
    /// The user message the turn inserted, as it began, if it inserted one
    /// the daemon knew then, which a prompt sent again answers with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) message: Option<rho_protocol::MessageId>,
    /// Whether a restart in place that interrupts the turn, once it
    /// `began`, has the restarted daemon continue it (see
    /// `sessions/restart_resume.rs`): only a turn with no time limit, of a
    /// session whose client takes the turns the daemon starts
    /// (`idle_wake: turn`). The turn that continues
    /// it is one the daemon starts, with no limit, so it must not run a
    /// turn its client would not have, nor outlive the limit of a turn
    /// that had one, such as `rho run --detach --timeout`'s.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) continues_after_restart: bool,
    /// The session whose `sessions` call started the turn, at any depth,
    /// or the interrupted turn this one continues, or the first whose
    /// message joined it when no session's call started it, unless that one
    /// started this session (see `prompter`), while the turn owes it the
    /// notice of its end (see `sessions/peer_wake.rs`). Cleared once a
    /// turn of the starter took that notice ([`JobRegistry::delivered`]).
    /// The notice lives in the daemon's memory until then, so a turn whose
    /// notice was not delivered, as one the daemon's end interrupted, tells
    /// a starter that loads later, in this daemon or a later one (see
    /// [`JobRegistry::untold_ends`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) starter: Option<Addressed>,
    /// What the turn's answer reported to the session that started its
    /// session, in a record a rho before 3.32 wrote, so a starter told of
    /// the end since reads it as the report it was. Never set now: reports
    /// are kept apart from the turns that made them
    /// ([`JobRecord::reports`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) report: Option<rho_sessions::app::starter_report::ReportKind>,
    /// Another session, whose message joined the turn, or whose `sessions`
    /// call started it when its session reports to another one, `starter`
    /// above, while the turn owes it the notice of its end, as `starter` is
    /// owed (see `sessions/peer_wake.rs`). The session that started this one
    /// joins as this even when the turn has no `starter`. Cleared once a turn
    /// of it took that notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) prompter: Option<Addressed>,
    /// The steers sent to the turn under an idempotency key, each written
    /// before its steer was answered, so a later load, in this daemon or a
    /// later one, answers a steer sent again with the key as the first was
    /// answered (see `sessions/steer_keys.rs`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) steer_keys: Vec<SentSteer>,
    /// The keys of the messages in the session's queue that a turn under way
    /// is to read (`Message::steers` in `sessions/queue/message.rs`), which
    /// the session's next turn takes over. One missing here only waits for a
    /// turn of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) queued_steers: Vec<KeyDigest>,
    /// The keys of the messages of the queue the turn read, each written
    /// before its message left the queue: one sent again answers with this
    /// turn, also where no row of the session names it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) read_queued: Vec<KeyDigest>,
    /// Who is behind the turn, a person included, where `prompter` names the
    /// session that prompted it; see `registry_prompted.rs`. `None` in a
    /// record an earlier daemon wrote. Read leniently: a kind a later
    /// daemon recorded reads as unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) prompted_by: Option<rho_protocol::PromptedBy>,
    /// Whether it runs a prompt of a person's, or of an agent's outside every
    /// session, which hands the session work as a person does
    /// (`Sender::Person`): once it begins, a finished session is active again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) written: bool,
}

/// A steer sent to a turn under an idempotency key, as its record keeps
/// it: the key's digest, never the key, and the id the steer was answered
/// with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::app::daemon_host) struct SentSteer {
    pub(in crate::app::daemon_host) digest: KeyDigest,
    pub(in crate::app::daemon_host) steer: rho_protocol::SteerId,
}

impl TurnRecord {
    /// Turn `id`, about to start for the prompt whose key `key_digest` is of.
    pub(super) fn of_prompt(id: rho_protocol::TurnId, key_digest: KeyDigest) -> Self {
        Self {
            id,
            ..Self::starting(Some(key_digest))
        }
    }

    /// A turn about to start, under a new id, for a prompt that named the
    /// key `key_digest` is of, which no restart continues.
    pub(super) fn starting(key_digest: Option<KeyDigest>) -> Self {
        Self {
            id: rho_protocol::TurnId::new(uuid::Uuid::new_v4().hyphenated().to_string()),
            waited_as: Vec::new(),
            key_digest,
            began: false,
            message: None,
            continues_after_restart: false,
            starter: None,
            report: None,
            prompter: None,
            steer_keys: Vec::new(),
            queued_steers: Vec::new(),
            read_queued: Vec::new(),
            prompted_by: None,
            written: false,
        }
    }
}

/// What the daemon removed of a session's `worktree`, for adding it back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Removed {
    /// It was a git worktree.
    Worktree(RemovedWorktree),
    /// It was a folder that held these, at least one, by their place.
    Folder(Vec<RemovedInFolder>),
}

/// A session's worktree as the daemon removed it, for adding it back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RemovedWorktree {
    /// The commit it had checked out.
    pub(super) commit: String,
    /// The branch to add it back on: the one it had checked out, or its own
    /// when it had none.
    pub(super) branch: Option<String>,
    /// The Git directory its repository's worktrees share, which a record of
    /// an older daemon lacks.
    pub(super) git_dir: Option<PathBuf>,
}

/// A git worktree the daemon removed with the folder that held it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct RemovedInFolder {
    /// Where it was, relative to the folder.
    pub(super) place: PathBuf,
    /// The Git directory its repository's worktrees share.
    pub(super) git_dir: PathBuf,
    /// The commit it had checked out.
    pub(super) commit: String,
    /// The branch it had checked out, `None` when it was on none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) branch: Option<String>,
}

impl JobRecord {
    /// Whether a linked machine started its session.
    pub(super) fn is_from_another_machine(&self) -> bool {
        self.linked_starter().is_some()
    }

    /// What started its session on a linked machine, if anything did.
    pub(super) fn linked_starter(&self) -> Option<rho_protocol::Starter> {
        let session = self.parent_address.clone().and_then(Addressed::into_remote);
        let machine = || self.started_by_machine.clone().map(Into::into);
        session.map(Into::into).or_else(machine)
    }

    /// Its worktree as the daemon removed it, `None` while it is on disk.
    pub(super) fn removed_worktree(&self) -> Option<Removed> {
        if !self.worktrees_removed.is_empty() {
            return Some(Removed::Folder(self.worktrees_removed.clone()));
        }
        let own = self.worktree.as_ref().map(|worktree| &worktree.branch);
        Some(Removed::Worktree(RemovedWorktree {
            commit: self.worktree_removed_at.clone()?,
            branch: self.worktree_branch.as_ref().or(own).cloned(),
            git_dir: self.worktree_git_dir.clone(),
        }))
    }

    /// The worktree rho made for its session or run, as it made it, if it can
    /// be told.
    pub(super) fn made_worktree(&self) -> Option<rho_sessions::worktree::Made> {
        let run = match &self.subject {
            JobSubject::Subagent { worktree, .. } => worktree.as_ref(),
            JobSubject::Session { .. } | JobSubject::Workflow { .. } => None,
        };
        let worktree = self.worktree.as_ref().or(run)?.clone();
        let repos = match self.worktree_repos.is_empty() {
            false => self.worktree_repos.clone(),
            // A folder's record by a rho that did not say of what still says
            // what the folder held when it was removed.
            true => {
                let held = self.worktrees_removed.iter();
                held.map(|one| one.place.clone()).collect()
            }
        };
        rho_sessions::worktree::Made::recorded(worktree, repos)
    }

    /// Records that the daemon removed its worktree, or, with `None`, that
    /// it is on disk again.
    pub(super) fn set_removed_worktree(&mut self, removed: Option<Removed>) {
        let (removed, folder) = match removed {
            Some(Removed::Worktree(removed)) => (Some(removed), Vec::new()),
            Some(Removed::Folder(worktrees)) => (None, worktrees),
            None => (None, Vec::new()),
        };
        self.worktrees_removed = folder;
        let own = self.worktree.as_ref().map(|worktree| &worktree.branch);
        (
            self.worktree_removed_at,
            self.worktree_branch,
            self.worktree_git_dir,
        ) = match removed {
            Some(removed) => (
                Some(removed.commit),
                removed.branch.filter(|branch| Some(branch) != own),
                removed.git_dir,
            ),
            None => (None, None, None),
        };
    }

    /// A new job `id` for the turns of `session` in `workspace`, before its
    /// first turn.
    pub(super) fn new_session(id: JobId, workspace: PathBuf, session: rho_sdk::SessionId) -> Self {
        Self::new(
            id,
            JobSubject::Session { session },
            JobState::Idle,
            workspace,
            None,
        )
    }

    /// A new job for subagent run `run` that job `parent` started in
    /// `workspace`, waiting for capacity.
    pub(super) fn new_subagent(
        parent: JobId,
        workspace: PathBuf,
        session: Option<rho_sdk::SessionId>,
        run: String,
        worktree: Option<rho_protocol::SessionWorktree>,
    ) -> Self {
        Self::new(
            JobId::generate(),
            JobSubject::Subagent {
                session,
                run: Some(run),
                worktree,
                started_by: RunStarter::Rho,
            },
            JobState::Queued,
            workspace,
            Some(parent),
        )
    }

    /// A new job for run `run` of a child that the agent runtime of job
    /// `parent`'s session started on its own in `workspace`, recorded under
    /// `session`. It takes no capacity of its own (its parent's turn holds
    /// it), so it is queued only until its run's first status.
    pub(super) fn new_runtime_child(
        parent: JobId,
        workspace: PathBuf,
        session: Option<rho_sdk::SessionId>,
        run: String,
    ) -> Self {
        Self::new(
            JobId::generate(),
            JobSubject::Subagent {
                session,
                run: Some(run),
                worktree: None,
                started_by: RunStarter::Runtime,
            },
            JobState::Queued,
            workspace,
            Some(parent),
        )
    }

    /// A new job for a drive of workflow run `run` that job `parent`
    /// started in `workspace`, running from the start: its agent nodes wait
    /// for capacity, the drive does not.
    pub(super) fn new_workflow(parent: JobId, workspace: PathBuf, run: RunId) -> Self {
        Self::new(
            JobId::generate(),
            JobSubject::Workflow { workflow_run: run },
            JobState::Running,
            workspace,
            Some(parent),
        )
    }

    /// The grant a request that asks for `asked` gets on this job: the
    /// session's own depth, whatever depth `asked` names, with the scope
    /// both `asked` and the job's limit allow. Every grant the record takes
    /// after it opens goes through here, so a prompt or a reopen narrows
    /// what a session's turn may do but never moves it deeper or shallower:
    /// a prompt from a session deeper in the tree, as from one the session
    /// started, leaves the sessions its turn starts at their own depth.
    pub(super) fn held(&self, asked: CallerContext) -> CallerContext {
        self.grant_limit
            .as_ref()
            .unwrap_or(&CallerContext::ROOT)
            .narrowed_to(&asked.scope)
    }

    /// Where the job sorts among others: by creation, then id. The latest
    /// job of a session's turns is the one that sorts last.
    pub(super) fn order(&self) -> (u64, &JobId) {
        (self.created_at, &self.id)
    }

    fn new(
        id: JobId,
        subject: JobSubject,
        state: JobState,
        workspace: PathBuf,
        parent: Option<JobId>,
    ) -> Self {
        let now = unix_now();
        Self {
            id,
            subject,
            state,
            workspace,
            parent,
            parent_address: None,
            started_by_machine: None,
            subagent_of: None,
            grant: CallerContext::ROOT,
            grant_limit: None,
            admission: Admission::Immediate,
            created_at: now,
            updated_at: now,
            outcome: None,
            turn: None,
            worktree: None,
            worktree_repos: Vec::new(),
            worktree_removed_at: None,
            worktree_git_dir: None,
            worktree_branch: None,
            worktrees_removed: Vec::new(),
            resume_after_restart: false,
            wake_starter_after_restart: false,
            agent: None,
            title: None,
            word: None,
            reports: Vec::new(),
            reports_to: None,
            questions: Vec::new(),
            next_input_request: first_input_request(),
            seen: rho_protocol::SessionSeen::default(),
            unseen_before_turn: None,
            told_nothing: false,
            person_waits: PersonWaits::No,
            waiting: WaitingOnSurfaces::default(),
            work: WorkFacts::default(),
            peer_hops: Vec::new(),
            opening: None,
            queue_ran: Vec::new(),
            presence: Presence::There,
            keeping: Keeping::Stored,
        }
    }
}

/// The grant of a record that names none.
fn root_grant() -> CallerContext {
    CallerContext::ROOT
}

/// The id a session's first input request gets.
fn first_input_request() -> rho_protocol::InputRequestId {
    rho_protocol::InputRequestId(0)
}

fn is_first_input_request(id: &rho_protocol::InputRequestId) -> bool {
    *id == first_input_request()
}

impl Admission {
    fn is_immediate(&self) -> bool {
        *self == Self::Immediate
    }
}

/// The current Unix time in seconds; 0 on a clock set before 1970.
pub(super) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since_epoch| since_epoch.as_secs())
}

/// The current Unix time in milliseconds; 0 on a clock set before 1970.
fn unix_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since_epoch| {
            u64::try_from(since_epoch.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Whether a record keeps no seen state, as every job's but a session's
/// whose turn ended, which its file leaves out.
fn is_unseen(seen: &rho_protocol::SessionSeen) -> bool {
    *seen == rho_protocol::SessionSeen::default()
}
