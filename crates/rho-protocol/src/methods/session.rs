//! Sessions: conversations the daemon hosts, named by their session id, the
//! id `rho sessions` and `/resume` show. While the daemon has a session
//! loaded, its turns are a job (see [`super::JOB_LIST`]); each prompt runs
//! one turn in the daemon, which keeps running when the client that sent it
//! disconnects. A client that attaches to a session receives its events as
//! notifications until it detaches (#1657).

use std::{collections::BTreeMap, ffi::OsString, fmt, path::PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    ContentBlock, Cursor, IdempotencyKey, InputRequest, JobState, MessageId, Seq, SessionEvent,
    SessionSetup, StreamId, TurnId,
};

/// Open a new session in a workspace, before its first prompt.
pub const SESSION_NEW: &str = "rho/session/new";
/// Open a new session that forks a saved one: a side conversation that
/// starts from its conversation.
pub const SESSION_FORK: &str = "rho/session/fork";
/// Start a turn on a session that has none in progress.
pub const SESSION_PROMPT: &str = "rho/session/prompt";
/// Look up a prompt sent before with an idempotency key, starting nothing.
pub const SESSION_PROMPT_SENT: &str = "rho/session/prompt_sent";
/// Stage input for a running turn's next model request.
pub const SESSION_STEER: &str = "rho/session/steer";
/// Withdraw a steer the running turn has not applied yet.
pub const SESSION_UNSTEER: &str = "rho/session/unsteer";
/// Receive a session's events as [`SESSION_EVENT`] notifications.
pub const SESSION_ATTACH: &str = "rho/session/attach";
/// Receive a session's events as [`SESSION_ATTACH`] does, without loading
/// it: for a client that only reads it.
pub const SESSION_OBSERVE: &str = "rho/session/observe";
/// Stop receiving a session's events.
pub const SESSION_DETACH: &str = "rho/session/detach";

/// Notification: one event of an attached session.
pub const SESSION_EVENT: &str = "rho/session/event";
/// Notification: the daemon dropped this client's attachment to a session.
pub const SESSION_DETACHED: &str = "rho/session/detached";

/// A session's id, the one `rho sessions` and `/resume` show. Opaque to
/// clients: send back the string the daemon gave.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct SessionId(String);

impl SessionId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A client's environment variables, which a daemon session's children
/// see in place of the daemon's own (#1659): its tools' commands and
/// background processes (minus provider credentials), its MCP servers,
/// hooks, and OpenAPI sources, its CLI subagents and Claude Code advisor
/// (credentials included), and the workflow runs it starts. Values are
/// secrets: the daemon never logs or saves them.
///
/// Its `RHO_TRUST_PROJECT_*` variables are the session's project trust
/// when it opens or reopens the session: the daemon's own environment
/// grants none. A later prompt's do not change it. Without
/// `RHO_TRUST_PROJECT_HOOKS`, or with it empty, the daemon's setting
/// decides for a client that knows it ([`super::HelloParams::hooks_setting`]),
/// and any other's trusts no hooks.
///
/// Its credential variables, such as `OPENAI_API_KEY`, and its
/// `RHO_CREDENTIAL_STORE` are the session's too, from when it opens or
/// reopens until the daemon unloads it: the session's models sign in with
/// them, and a variable in the daemon's own environment never does (#1779).
/// Without the variables the session reads the daemon's own credential
/// store.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct ClientEnvironment {
    variables: BTreeMap<String, String>,
    /// [`Self::knows_hooks_setting`]; never sent.
    #[serde(skip)]
    knows_hooks_setting: bool,
}

impl ClientEnvironment {
    /// This process's environment. A variable whose name or value is not
    /// UTF-8 is left out, since the wire carries strings. So is one whose
    /// name holds `=`, which no command can be started with: Windows keeps
    /// each drive's working directory in the environment under such a name
    /// (`=C:`), and the daemon refuses an environment that has one.
    pub fn of_this_process() -> Self {
        Self::of(std::env::vars_os())
    }

    /// The variables of `environment` a client sends (see
    /// [`Self::of_this_process`]).
    fn of(environment: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        environment
            .into_iter()
            .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
            .filter(|(name, _)| !name.contains('='))
            .collect()
    }

    /// Whether it has no variable.
    pub fn is_empty(&self) -> bool {
        self.variables.is_empty()
    }

    /// This environment, from a client that knows the daemon's setting that
    /// trusts projects' hooks. The connection marks each environment it
    /// reads so once its hello said it does ([`super::HelloParams::hooks_setting`]).
    pub fn knowing_hooks_setting(mut self) -> Self {
        self.knows_hooks_setting = true;
        self
    }

    /// Whether leaving out `RHO_TRUST_PROJECT_HOOKS` means the daemon's
    /// setting decides. It means no trust in any other environment, as one
    /// just read or built is.
    pub fn knows_hooks_setting(&self) -> bool {
        self.knows_hooks_setting
    }

    /// Every variable, by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.variables
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }
}

impl FromIterator<(String, String)> for ClientEnvironment {
    fn from_iter<I: IntoIterator<Item = (String, String)>>(variables: I) -> Self {
        Self {
            variables: variables.into_iter().collect(),
            knows_hooks_setting: false,
        }
    }
}

impl IntoIterator for ClientEnvironment {
    type Item = (String, String);
    type IntoIter = std::collections::btree_map::IntoIter<String, String>;

    fn into_iter(self) -> Self::IntoIter {
        self.variables.into_iter()
    }
}

/// Shows only how many variables there are: the values are secrets.
impl fmt::Debug for ClientEnvironment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientEnvironment")
            .field("len", &self.variables.len())
            .finish_non_exhaustive()
    }
}

/// Params of [`SESSION_NEW`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionNewParams {
    /// The session's workspace, an absolute path to an existing directory.
    /// The daemon reads config and agents for it as `rho` started there
    /// would.
    pub cwd: PathBuf,
    /// The client's environment, which the session's processes run with
    /// until a prompt brings another.
    pub environment: ClientEnvironment,
    /// The agent the session runs as, by id, one of the workspace's as
    /// `rho --agent` finds them; absent, the default agent. One the
    /// workspace does not define, or that cannot run as a session's own
    /// agent, is [`crate::ErrorCode::SessionOpenFailed`]; one whose
    /// definition names another runtime than rho's, except that runtime's
    /// built-in agent, is [`crate::ErrorCode::AgentNotForSessions`]. What
    /// runs the agent is [`super::SessionNewParams::runtime`]. A session reopened
    /// later runs as the agent, and on the runtime, it was saved with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The client's choices for the session.
    #[serde(default, skip_serializing_if = "SessionSetup::is_default")]
    pub setup: SessionSetup,
    /// The session whose turn starts this one, such as the session of an
    /// agent that starts a peer through session control (#1714). The daemon
    /// records the job writing that session as the new session's job's
    /// [`super::JobSummary::parent`], and the new session's turns then wait
    /// for capacity in the daemon-wide agent budget, as subagent runs do
    /// ([`super::JobState::Queued`]). The new session saves, as
    /// [`super::DetailedSessionSummary::parent`], that session, or, when a
    /// subagent run or workflow node writes it, the session whose turn runs
    /// that run or workflow. A session no job of the daemon writes, such as
    /// one an in-process rho runs, records no parent, in the job or the
    /// saved session, but the new session's turns still share the budget.
    /// The new session also opens in the permission mode, on the runtime
    /// and model, and at the reasoning level, a person chose for the
    /// sessions the nearest session a person or session control opened
    /// starts: `parent` itself, or the session whose turn runs the subagent
    /// or workflow node writing it ([`super::SessionChange::StartedSessionPermissionMode`],
    /// [`super::SessionChange::StartedSessionModel`],
    /// [`super::SessionChange::StartedSessionRuntime`],
    /// [`super::SessionChange::StartedSessionReasoning`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<SessionId>,
    /// What the session may do through session control until a prompt
    /// brings another grant; absent, what `environment` carries
    /// (`RHO_SESSION_DEPTH`, `RHO_SESSION_SCOPE`), which is no limit when
    /// it carries none. With a `parent` whose session a job of the daemon
    /// writes, the session opens with no more than a session that job's
    /// turn starts may have: at least one level deeper than its grant,
    /// with no access or workspace it lacks. A session that opens with a
    /// limit keeps it as its job's [`super::JobSummary::grant_limit`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<super::SessionGrant>,
    /// Whether the session works in a git worktree of its own (#1673), so
    /// sessions in one repository cannot overwrite each other's edits. The
    /// daemon adds a worktree of the repository `cwd` is in, on a new
    /// branch, under its rho home, and opens the session at `cwd`'s place in
    /// it. The branch starts from the `origin` remote's default branch,
    /// fetched first, or from the repository's `HEAD` when there is no
    /// `origin`, the fetch fails or takes over 30 seconds, or the daemon's
    /// `git.worktree_from_remote` is off. A `cwd` in no git repository that
    /// holds some, up to two folders below it, gets one of each that
    /// [`super::SessionNewParams::worktree_repos`] names, or of its only one. A `cwd` in no git
    /// repository that holds none, or one git cannot add a worktree of, is
    /// [`crate::ErrorCode::SessionOpenFailed`]. The daemon's own pass
    /// removes the worktree once it is clean, merged, not locked, and unused
    /// for a day, and [`super::WORKTREE_PRUNE`] does without waiting the
    /// day. Either keeps its branch, and the daemon adds the worktree back
    /// when the session reopens; [`SessionNewResponse::worktree`] and
    /// [`super::JobSummary::worktree`] name it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree: bool,
    /// What runs the session's turns ([`super::RUNTIME_LIST`] lists them).
    /// `rho` runs the agent [`Self::agent`] names on rho's own loop. Another
    /// runtime runs the session as its built-in agent, whose id is the
    /// runtime's name, when it names none, and `claude-cli` also as
    /// an agent of rho's that can run there
    /// ([`super::AgentInfo::runtimes`]). An agent that cannot run on the
    /// runtime is [`crate::ErrorCode::InvalidParams`], whose message says
    /// why. Absent, the agent [`Self::agent`] names runs on its own runtime. An
    /// agent of the user's whose runtime is not rho never runs a session:
    /// [`crate::ErrorCode::AgentNotForSessions`]. A value this daemon does
    /// not know is [`crate::ErrorCode::InvalidParams`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<super::AgentRuntime>,
    /// The session on another machine whose turn starts this one, for a
    /// session a linked machine starts through session control: what
    /// [`Self::parent`] names for a session of this daemon. The daemon
    /// takes it only from the linked machine it names
    /// ([`crate::Caller::bridge_peer`]), refusing one that names another
    /// machine with [`crate::ErrorCode::InvalidParams`], and records it as
    /// the new session's [`super::JobSummary::parent_address`] and
    /// [`super::DetailedSessionSummary::parent_address`]. A daemon that
    /// does not name [`super::DaemonFeature::Mesh`] ignores it.
    ///
    /// NEXT_MAJOR(rho-protocol): fold started_by into SessionNewParams::parent as a SessionAddress and remove SessionNewParams::started_by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<super::SessionAddress>,
    /// The linked machine whose call starts this session with no session
    /// of its own, as an outside agent's call there does: what
    /// [`Self::started_by`] names for a session's call, and never sent
    /// with it. The daemon takes it only from the linked machine it names
    /// ([`crate::Caller::bridge_peer`]), refusing one that names another
    /// machine, or comes with `started_by`, with
    /// [`crate::ErrorCode::InvalidParams`], and records it as the new
    /// session's [`super::JobSummary::started_by_machine`] and
    /// [`super::DetailedSessionSummary::started_by_machine`]. A daemon that
    /// does not name [`super::DaemonFeature::MachineStarter`] ignores it.
    ///
    /// NEXT_MAJOR(rho-protocol): name a session's starter with one field that is a session address or a machine, and remove SessionNewParams::started_by_machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by_machine: Option<super::MachineStarter>,
    /// Options the runtime's agent opens the session with, by the id of
    /// one of its ACP select config options, such as Devin's `platform`:
    /// one of [`super::RuntimeInfo::options`]. An omitted option inherits the
    /// agent definition, then the machine’s runtime default, then the program’s. The session keeps them and sets them as each
    /// turn starts its agent; [`super::SessionChange::RuntimeOptions`]
    /// replaces them until a turn's prompt first reaches its agent.
    ///
    /// Options on rho's own loop, the option the runtime's model is (choose
    /// it with [`super::SessionChange::Model`]), or, once the daemon has seen
    /// the runtime's options, one of the agent's model or mode category
    /// (set the mode with [`super::SessionChange::PermissionMode`]) or an
    /// option its agent does not offer, are
    /// [`crate::ErrorCode::InvalidParams`], naming the option. Values are
    /// the first turn's to check, against what the agent offers then: a
    /// turn whose agent does not take an option or its value fails before
    /// its prompt, naming the values it takes when the value is the
    /// problem, and leaves them to change. A
    /// daemon that does not name [`super::DaemonFeature::RuntimeOptions`]
    /// ignores them.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub runtime_options: std::collections::BTreeMap<String, String>,
    /// The permission mode the session opens in, in place of the one its
    /// config or its starter's choice would give it
    /// ([`super::SessionChange::StartedSessionPermissionMode`]); absent,
    /// that one. Checked as [`super::SessionChange::PermissionMode`] is on
    /// an open session: a mode its runtime does not take, such as one
    /// stricter than Bypass on Devin, is
    /// [`crate::ErrorCode::PermissionModeUnsupported`] naming the modes it
    /// takes ([`super::RuntimeInfo::permission_modes`] lists them first),
    /// [`crate::ErrorCode::SessionOpenFailed`] from a daemon of an earlier
    /// minor, as is the config's mode when it names none, and one more
    /// permissive
    /// than its grant allows ([`super::SessionGrant::max_permission_mode`],
    /// as a linked machine's grant caps it) is
    /// [`crate::ErrorCode::InvalidParams`]. A linked machine, which changes
    /// no session's mode, opens one only in a mode no more permissive than
    /// the session would open in without it; a looser one is
    /// [`crate::ErrorCode::InvalidParams`], and one the session's runtime
    /// does not take is [`crate::ErrorCode::SessionOpenFailed`], once the
    /// session opened in its config's mode, which the runtime must take. A
    /// refused open leaves no session, nor a worktree added for it.
    /// A daemon that does not name
    /// [`super::DaemonFeature::NewSessionPermissionMode`]
    /// ignores it and opens the session in that other mode, which the
    /// answer's options show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<super::PermissionMode>,
    /// For a [`Self::worktree`] session whose `cwd` is in no git
    /// repository: those it holds to add a worktree of, by their folders
    /// relative to `cwd` with `/` between parts, up to two below it; empty,
    /// the one it holds. All are on one new branch, under one new folder
    /// that holds each at its place in `cwd`, which the session works in and
    /// [`super::SessionNewResponse::worktree`] names. All are added or none.
    ///
    /// A name `cwd` does not hold, none for a `cwd` that holds several (the
    /// message names them), two checkouts of one repository, a `cwd` in a
    /// repository, or names without `worktree`, is
    /// [`crate::ErrorCode::InvalidParams`]. A daemon that does not name
    /// [`super::DaemonFeature::RepoWorktrees`] ignores it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worktree_repos: Vec<String>,
    /// Whether nobody is there to see a warning as the session opens, as
    /// for `rho run --detach`, or the client shows none. The session then
    /// does not open while a hook that blocks tools may be missing
    /// ([`super::MissingHook::may_block`]):
    /// [`crate::ErrorCode::SessionOpenFailed`], naming the file and the
    /// entry. A session another session starts follows its starter instead.
    /// A daemon of an earlier minor ignores it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unattended: bool,
}

/// Result of [`SESSION_NEW`]: the session is loaded and its job is
/// [`crate::JobState::Idle`]. `rho sessions` lists the session once its
/// first prompt is saved; [`super::JOB_LIST`] shows its job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionNewResponse {
    pub session: SessionId,
    /// The session's settings and the choices it offers, which
    /// [`super::SESSION_CONFIGURE`] changes.
    pub options: super::SessionOptions,
    /// The worktree the session works in, for one opened with
    /// [`SessionNewParams::worktree`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<SessionWorktree>,
}

/// Params of [`SESSION_FORK`]. The fork starts from the session's
/// conversation as last saved and never writes back to it. It works in
/// the session's workspace as the agent the session was saved as, with its
/// model, tools, and added directories, so a provider's prompt cache can
/// serve the shared conversation. It opens in
/// [`crate::PermissionMode::Supervised`], or in
/// [`crate::PermissionMode::Plan`] when the session was saved in plan mode,
/// and its first turn tells the model it works beside the session.
///
/// A session that saved nothing is [`crate::ErrorCode::SessionNotFound`];
/// a fork, a subagent's or workflow node's session, or one rebound to
/// another agent is [`crate::ErrorCode::SessionOpenFailed`]; one another
/// process has open is [`crate::ErrorCode::SessionInUse`]. The fork is
/// saved as the session's: [`super::SESSION_LIST`] leaves it out, and
/// [`super::SESSION_DELETE`] of the session deletes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionForkParams {
    /// The saved session to fork.
    pub session: SessionId,
    /// The client's environment, as [`SessionNewParams::environment`].
    pub environment: ClientEnvironment,
    /// The client's choices for the fork, as [`SessionNewParams::setup`].
    #[serde(default, skip_serializing_if = "SessionSetup::is_default")]
    pub setup: SessionSetup,
}

/// Result of [`SESSION_FORK`]: the fork is loaded and its job is
/// [`crate::JobState::Idle`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionForkResponse {
    pub session: SessionId,
    /// The fork's settings and the choices it offers, which
    /// [`super::SESSION_CONFIGURE`] changes.
    pub options: super::SessionOptions,
}

/// A git worktree the daemon added for a session to work in (#1673).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionWorktree {
    /// The branch checked out in the worktree, new when the worktree was
    /// added, from where [`SessionNewParams::worktree`] says.
    pub branch: String,
    /// The worktree's root directory, under the daemon's rho home: what
    /// `git worktree remove` takes.
    pub path: PathBuf,
    /// The workspace the session was asked to open in, in the checkout the
    /// worktree was added from. The session works at the same place in the
    /// worktree.
    pub origin: PathBuf,
}

/// Params of [`SESSION_PROMPT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionPromptParams {
    pub session: SessionId,
    /// The user message: at least one block besides
    /// [`ContentBlock::Context`], which reaches the model but is not part of
    /// the saved message, or the prompt is refused as
    /// [`crate::ErrorCode::InvalidParams`], as is one with an image whose
    /// data is not a base64 PNG, JPEG, GIF, or WebP of the declared type
    /// within the daemon's image limit. Text and images reach the model as
    /// written. A resource reaches it as its text, and a resource link as
    /// its description, else its name, each fenced under its URI (#1670). A
    /// slash command the message starts with that the session runs, such as
    /// `/init`, a prompt template, or an MCP prompt, is expanded first, as
    /// `rho run` expands it.
    pub content: Vec<ContentBlock>,
    /// How long the turn may run, in milliseconds from when the daemon
    /// takes the prompt. A turn still running then is cancelled and ends
    /// [`crate::TurnOutcome::TimedOut`]. `None` sets no limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// The prompting client's environment, which the processes this turn
    /// starts run with, and those of later turns until another prompt
    /// brings another. Processes already running keep theirs. One whose
    /// project trust is not the session's is refused as
    /// [`crate::ErrorCode::ProjectTrustMismatch`].
    pub environment: ClientEnvironment,
    /// What this turn, and later turns until another prompt, may do
    /// through session control; absent, what `environment` carries, as for
    /// [`SessionNewParams::grant`]. The daemon records it on the session's
    /// job when the turn starts, held to the job's
    /// [`super::JobSummary::grant_limit`]: a prompt that asks for more than
    /// the limit is not refused, its turn runs under the limit. Only its
    /// scope counts: the turn runs at the session's own depth, the one it
    /// opened at, whatever `depth` the prompt names, so a prompt from a
    /// deeper session never runs the session, or those it starts, deeper.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): name only the scope a prompt narrows the turn to (access and workspaces), not a SessionGrant whose depth the daemon ignores.
    ///
    /// The field stays a [`super::SessionGrant`] in a minor, and session
    /// control sends its caller's depth plus one, which an older daemon
    /// still reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<super::SessionGrant>,
    /// The client's name for this prompt, which makes sending it again
    /// safe, as after a connection that closed before the answer came. A
    /// prompt whose key an earlier prompt on the session named starts no
    /// turn: it answers as the first one does, once that one's turn began,
    /// with [`SessionPromptResponse::sent_again`] set. The daemon compares
    /// only the key, never the content. It knows a key as long as the
    /// session keeps the user message its prompt saved, across restarts
    /// too, and the key of a prompt that saved none, such as `/compact`,
    /// while the daemon has the session loaded or the prompt's turn is the
    /// session's latest. A turn that ended before it began ran nothing and
    /// frees its key: sending the prompt again starts a turn. An empty key
    /// is [`crate::ErrorCode::InvalidParams`]. The daemon never shows a key
    /// to clients.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<IdempotencyKey>,
    /// Who the prompt speaks for, which decides whether the daemon saves
    /// and shows it as a user message; absent, the person. Which session
    /// sent a saved one is [`super::SessionPromptQuery::from`].
    #[serde(default, skip_serializing_if = "PromptAuthor::is_person")]
    pub author: PromptAuthor,
}

/// Who a prompt speaks for, which decides whether the daemon keeps it as a
/// user message. Protocol minors may add authors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PromptAuthor {
    /// The person, or a session that sends it for them
    /// ([`super::SessionPromptQuery::from`]): the daemon saves the prompt
    /// as a user message and shows it to attached clients.
    #[default]
    Person,
    /// The client, sending a command on the person's behalf, as a workflow
    /// hub's start is: the daemon runs it without saving or showing a user
    /// message for it. Only a `/workflow:` start may come from the client;
    /// any other prompt ends before it began, as a command the session
    /// cannot run does.
    Client,
    /// An author a newer client sends that this daemon does not know; the
    /// prompt is refused as [`crate::ErrorCode::InvalidParams`]. Clients
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl PromptAuthor {
    fn is_person(&self) -> bool {
        *self == Self::Person
    }
}

/// The `data` of a [`crate::ErrorCode::ProjectTrustMismatch`] error: the
/// `RHO_TRUST_PROJECT_*` variables the session's trust and the prompting
/// client's differ in. At least one list has a name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProjectTrustMismatch {
    /// The variables that grant trust the session opened with and the
    /// prompting client's environment does not, such as
    /// `RHO_TRUST_PROJECT_HOOKS`.
    pub session_only: Vec<String>,
    /// The variables that grant trust the prompting client's environment
    /// does and the session opened without.
    pub client_only: Vec<String>,
}

/// Result of [`SESSION_PROMPT`]: the turn began: it saved its prompt, or,
/// for `/compact`, its compaction started; or, for a session another job
/// started ([`SessionNewParams::parent`]), it queued for capacity in the
/// daemon-wide agent budget. The turn runs on in the daemon;
/// [`super::JOB_LIST`] reports how it ends.
///
/// A turn that ends before it began answers with an error
/// instead: [`crate::ErrorCode::TurnEnded`], whose `data` is the turn's
/// [`crate::TurnOutcome`], or [`crate::ErrorCode::DaemonStopping`] when the
/// daemon stopped it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionPromptResponse {
    /// The turn the prompt started, or, for a prompt sent again with its
    /// [`SessionPromptParams::idempotency_key`], the turn it started the
    /// first time. The turn's [`SessionEvent::State`]s and its
    /// [`SessionEvent::TurnEnded`] carry it.
    pub turn: TurnId,
    /// The user message the prompt inserted, which its turn's
    /// [`SessionEvent::UserMessage`] carries and a replay of the saved
    /// message repeats; for a prompt sent again, the one the first prompt
    /// inserted. Absent when the daemon does not know it: the turn queued
    /// for capacity before it inserted one, a client's workflow start
    /// inserts none, or the daemon predates the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<MessageId>,
    /// Whether the prompt's key is one an earlier prompt on the session
    /// named, so the prompt started nothing: `turn` and `message` are the
    /// earlier prompt's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sent_again: bool,
    /// Whether the prompt waits in the session's queue
    /// ([`super::SessionPromptQuery::queue`]), so its turn has not started.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queued: bool,
}

impl SessionPromptResponse {
    /// The answer to a prompt that started `turn`, which inserted `message`
    /// if the daemon knows it.
    pub fn new(turn: TurnId, message: Option<MessageId>) -> Self {
        Self {
            turn,
            message,
            sent_again: false,
            queued: false,
        }
    }

    /// The answer to a prompt sent again: `turn` and `message` are
    /// those of the prompt that named its key first.
    pub fn retry(turn: TurnId, message: Option<MessageId>) -> Self {
        Self {
            sent_again: true,
            ..Self::new(turn, message)
        }
    }

    /// The answer, of a prompt that waits in the session's queue
    /// ([`Self::queued`]).
    #[must_use]
    pub fn waiting(self) -> Self {
        Self {
            queued: true,
            ..self
        }
    }
}

/// Params of [`SESSION_PROMPT_SENT`]: whether an earlier prompt on
/// `session` named `idempotency_key`, which a client asks before it holds a
/// prompt back, so a prompt sent again is answered at once instead of after
/// the turn under way. Daemons that name
/// [`super::DaemonFeature::PromptRetries`] serve it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionPromptSentParams {
    pub session: SessionId,
    pub idempotency_key: IdempotencyKey,
}

impl SessionPromptSentParams {
    pub fn new(session: SessionId, idempotency_key: IdempotencyKey) -> Self {
        Self {
            session,
            idempotency_key,
        }
    }
}

/// Result of [`SESSION_PROMPT_SENT`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionPromptSentResponse {
    /// How [`SESSION_PROMPT`] answers the prompt sent again with the key, as
    /// [`SessionPromptResponse::retry`] does, once the earlier prompt's turn
    /// began and inserted its message; absent when the session knows no
    /// earlier prompt naming the key, or is not loaded, which a prompt
    /// with the key then learns from [`SESSION_PROMPT`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<SessionPromptResponse>,
}

impl SessionPromptSentResponse {
    pub fn new(answer: Option<SessionPromptResponse>) -> Self {
        Self { answer }
    }
}

/// Params of [`SESSION_ATTACH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionAttachParams {
    pub session: SessionId,
    /// The last event this client has, to resume after it. Absent, from
    /// another stream, or older than the daemon keeps: [`Replay::Reset`],
    /// unless [`Self::after_entry`] resumes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Cursor>,
    /// The environment the session opens with if this attach reopens it
    /// (#1661): its processes run with it until a prompt brings another.
    /// A session the daemon has loaded keeps its own.
    pub environment: ClientEnvironment,
    /// The client's choices for the session if this attach reopens it. A
    /// session the daemon has loaded keeps its own, and one a prompt
    /// reopened has none.
    #[serde(default, skip_serializing_if = "SessionSetup::is_default")]
    pub setup: SessionSetup,
    /// The last [`SessionEventParams::after_entry`](super::SessionEventParams::after_entry)
    /// the stream sent this client (not one a [`super::SESSION_HISTORY`] page
    /// carried), to resume after it when [`Self::after`] cannot: the stream
    /// changed, as after an unload or a daemon restart, or no longer buffers
    /// that cursor. The daemon then answers with a
    /// [`super::ReplayStart::AfterEntry`] ([`SessionAttachResponse::start`]). An entry
    /// the session's conversation no longer holds, as after a rewind,
    /// resets. A daemon that does not name
    /// [`super::DaemonFeature::EntryCursors`] ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_entry: Option<super::EntryId>,
    /// Bounds a reset to the newest entries ([`super::ReplayWindow`]). A resume
    /// from `after_entry` that would send more than such a reset resets this
    /// way instead; one that would not resumes, even when the newest entry
    /// alone is past the window. Absent, a reset replays the whole
    /// conversation. A daemon that does not name
    /// [`super::DaemonFeature::ReplayWindows`] ignores it, as does a session
    /// an agent runtime ran, which saves no entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<super::ReplayWindow>,
    /// IDs of the surfaces this client still has for this session, not every
    /// surface it has seen. On a resume the first update to a missing surface
    /// carries it whole. An empty list means none; omit to receive updates
    /// unchanged. Resets and older daemons ignore this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_surfaces: Option<std::collections::BTreeSet<String>>,
    /// Leaves large tool output out of the replay and the live events that
    /// follow, for [`super::SESSION_TOOL_OUTPUT`] to fetch
    /// ([`super::ToolOutputDeferral`]); absent, every item comes whole. It
    /// holds until the client attaches or observes the session again. A
    /// daemon that does not name [`super::DaemonFeature::DeferredToolOutput`]
    /// ignores it, as does a session an agent runtime ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defer_tool_output: Option<super::ToolOutputDeferral>,
    /// As [`super::SessionNewParams::unattended`], for a session this attach
    /// reopens. One that is loaded is attached to as it is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unattended: bool,
}

/// Params of [`SESSION_OBSERVE`]. A session the daemon has loaded is
/// attached as [`SESSION_ATTACH`] attaches it. A saved session it has not
/// loaded stays unloaded: the daemon replays it as its file keeps it, with
/// how its last turn ended, then detaches the client as
/// [`DetachReason::NotLoaded`]. Observing starts nothing of the session, no
/// MCP server, OpenAPI source, or hook, and so carries no environment or
/// setup. With no MCP server connected, such a replay titles the session's
/// MCP tool calls by their names alone.
///
/// A session a subagent run under way is writing is followed through the
/// run's stream, once the run has opened the session; until then the
/// observe is refused as `SessionBusy`. The stream's one turn is the run,
/// and the client is detached as [`DetachReason::NotLoaded`] after the run
/// ends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionObserveParams {
    pub session: SessionId,
    /// The last event this client has, to resume after it, as for
    /// [`SESSION_ATTACH`]. A session observed unloaded resets, unless
    /// [`Self::after_entry`] resumes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Cursor>,
    /// As [`SessionAttachParams::after_entry`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_entry: Option<super::EntryId>,
    /// As [`SessionAttachParams::window`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<super::ReplayWindow>,
    /// As [`SessionAttachParams::known_surfaces`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_surfaces: Option<std::collections::BTreeSet<String>>,
    /// As [`SessionAttachParams::defer_tool_output`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defer_tool_output: Option<super::ToolOutputDeferral>,
}

/// Result of [`SESSION_ATTACH`] and [`SESSION_OBSERVE`]. The session's
/// events then arrive as [`SESSION_EVENT`] notifications, never before this
/// response. Attaching or observing again on the same connection replaces
/// the earlier attachment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionAttachResponse {
    /// The stream the events belong to; a cursor names it to resume.
    pub stream: StreamId,
    /// The directory the session works in: the one it was saved in, for a
    /// session the daemon reopened (#1661).
    pub workspace: PathBuf,
    pub replay: Replay,
    /// How many events the replay holds: the first this many
    /// [`SESSION_EVENT`] notifications after this response replay what the
    /// client missed, and the rest are live (#1669). A reset replays the
    /// last turn's [`super::SessionEvent::TurnEnded`] until the next turn
    /// saves, under that turn's id. A loaded session's replay ends with its
    /// [`super::SessionEvent::Activity`].
    pub replay_events: u64,
    /// The session's job state when the attachment began, which the replay
    /// ends in.
    pub state: JobState,
    /// The turn `state` is of: the one under way, or the last one, whose
    /// end a reset's replay holds as the [`super::SessionEvent::TurnEnded`]
    /// carrying this id. Absent only while the session has run no turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnId>,
    /// How long, in milliseconds, `turn` had been under way when the
    /// attachment began, so a client shows the turn's clock from its start
    /// rather than from the attach. Absent while no turn is under way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_elapsed_ms: Option<u64>,
    /// The input requests open when the attachment began, oldest first:
    /// what a client may answer even when the replay no longer holds the
    /// events that opened them (#1660). The replay may repeat some; an
    /// input request's id names it.
    pub inputs: Vec<InputRequest>,
    /// The session's title when the attachment began; absent until it has
    /// one. Saved transcripts hold no [`super::SessionEvent::TitleChanged`],
    /// so a reset may not replay the one that set it (#1670).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The session's options when the attachment began; a later
    /// [`super::SessionEvent::OptionsChanged`] replaces them.
    pub options: super::SessionOptions,
    /// The session's background work when the attachment began; a later
    /// [`super::SessionEvent::Background`] replaces it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub background: Vec<super::BackgroundWork>,
    /// Set on a [`super::Replay::Tail`] that resumes from the query's
    /// `after_entry`, not from its seq cursor; absent on every other answer.
    /// Read both fields through [`Self::start`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_after: Option<super::EntryId>,
    /// Set on a [`super::Replay::Reset`] a [`super::ReplayWindow`] bounded, when it
    /// left older saved entries out: those up to and including this one,
    /// which [`super::SESSION_HISTORY`] pages back through from `through: earlier`.
    /// Absent on every tail, and on a reset that starts at the session's
    /// beginning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier: Option<super::EntryId>,
    /// The session's queue; absent when nothing waits, as from a daemon
    /// that does not name [`super::DaemonFeature::PromptQueue`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<super::SessionQueue>,
    /// What the session runs without because a hooks file is wrong, as its
    /// hooks report lists it ([`super::SessionHooksReport::missing`]), which
    /// a daemon refuses during a turn. A client that shows it tells the
    /// person at once. Empty from a daemon of an earlier minor, on an
    /// observe of a session that is neither loaded nor written by a run
    /// under way of a subagent or a workflow's agent, and for a run on an
    /// external agent runtime, which runs none of Rho's hooks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<super::MissingHook>,
}

/// What the events after a [`SessionAttachResponse`] start with.
///
/// Closed on purpose, unlike the event enums: a client cannot follow events
/// it does not know how to start from, so a new kind is a protocol major.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Replay {
    /// The events after the client's cursor follow, or, when the answer
    /// names [`super::SessionAttachResponse::resumed_after`], those after
    /// that entry ([`super::SessionAttachResponse::start`]).
    Tail,
    /// Discard what you have for this session, cursor included: its saved
    /// transcript follows, then the turn in progress.
    Reset,
}

/// Params of [`SESSION_DETACH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionDetachParams {
    pub session: SessionId,
}

/// Result of [`SESSION_DETACH`]: no events of the session follow. Detaching
/// a session this connection has not attached also succeeds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionDetachResponse {}

/// Params of the [`SESSION_EVENT`] notification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct SessionEventParams {
    pub session: SessionId,
    /// Rises by one per live event. A reset's transcript events carry 0,
    /// except the last, which carries the seq the turn in progress began
    /// after; a tail resumed from an entry numbers its replay the same
    /// way. So the highest seq a client has seen since its attach
    /// response, once above 0, is always a cursor it can resume from: one
    /// that detaches partway through a transcript resets again.
    pub seq: Seq,
    pub event: SessionEvent,
    /// When the event happened, in unix milliseconds. A replay sends the
    /// time the event first had: a buffered event's own, and a saved row's
    /// as the session file keeps it, to the second, which the rows one step
    /// saved share. Absent when the daemon does not know it, as for the
    /// state a reset replays ahead of the transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<u64>,
    /// What the [`SessionEvent::Card`] beside it is about, typed, when that
    /// card shows a notification. Absent beside any other event, and beside
    /// a card saved before the daemon typed them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification: Option<Box<crate::display::NotificationInfo>>,
    /// Set when the events before this one show the session's saved
    /// conversation up to and including this entry, and nothing saved after
    /// it: in a replay, on the event after a saved entry once every event
    /// of it went out (a call's open waits for its result, so an entry
    /// between the two gets none), the newest where several meet, and on
    /// the first event of a replay that starts after an entry, with that
    /// entry or a later one; live, on the first event after the daemon
    /// saved, which it does before it sends a turn's
    /// [`SessionEvent::TurnEnded`]. A client keeps the last one the stream
    /// sent as a cursor that outlasts the stream
    /// ([`super::SessionAttachParams::after_entry`]). Only a daemon that names
    /// [`super::DaemonFeature::EntryCursors`] sends it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_entry: Option<super::EntryId>,
    /// Who wrote the [`SessionEvent::UserMessage`] beside it, when the
    /// person did not: another session ([`super::SessionPromptQuery::from`]), or
    /// rho itself. Live and replayed alike. Absent beside any other event,
    /// beside the person's own message, and from a daemon that does not
    /// name [`super::DaemonFeature::MessageOrigins`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add origin to SessionEvent::UserMessage and remove SessionEventParams::origin, HistoryEvent::origin and StreamEvent::origin.
    ///
    /// [`SessionEvent::UserMessage`]'s fields are public and the variant is
    /// not `#[non_exhaustive]`, so a field is a major change; until then the
    /// origin rides beside the event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<super::MessageOrigin>,
    /// What the person replied or reacted to in a bot’s private chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<Box<super::PromptAbout>>,
}

impl SessionEventParams {
    /// The event, with no time, notification, entry or origin.
    pub fn new(session: SessionId, seq: Seq, event: SessionEvent) -> Self {
        Self {
            session,
            seq,
            event,
            at: None,
            notification: None,
            after_entry: None,
            origin: None,
            about: None,
        }
    }
}

/// Params of the [`SESSION_DETACHED`] notification. No events of the
/// session follow; attach again, with the client's cursor, to resume.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SessionDetachedParams {
    pub session: SessionId,
    pub reason: DetachReason,
}

/// Why the daemon dropped an attachment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DetachReason {
    /// The client fell too far behind, the daemon unloaded the session, as
    /// a delete that failed after it unloaded the session does, or the
    /// session's conversation moved to another node of its tree; attach
    /// again with the client's cursor.
    Lagged,
    /// The daemon is stopping.
    DaemonStopping,
    /// The daemon is re-executing in place, for an upgrade or a restart, and
    /// closes the connection next. Connect again, which waits until the
    /// daemon answers, and attach with the client's cursor; the restarted
    /// daemon answers with [`Replay::Reset`].
    Restarting,
    /// The session was deleted ([`super::SESSION_DELETE`]).
    Deleted,
    /// An observe ([`SESSION_OBSERVE`]) found the session unloaded: the
    /// replay was the session as its file keeps it, and nothing follows.
    /// Observe again to read it again.
    NotLoaded,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[path = "session_steer.rs"]
mod steer;
pub use steer::*;

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
