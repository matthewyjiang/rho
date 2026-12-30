//! What each action takes and returns. Front ends publish the params as
//! their input schemas and return the results as JSON, so every front end
//! answers the same call the same way.

use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroUsize,
    path::PathBuf,
    time::Duration,
};

use rho_protocol::{
    Cursor, InputRequest, InputRequestId, JobId, JobState, JobSummary, QuestionAnswer, QueuePlace,
    Seq, SessionId, SessionWorktree, SteerId, StreamId, TurnId, TurnOutcome,
};
use schemars::JsonSchema;
use serde::{de::Error as _, Deserialize, Deserializer, Serialize};

use rho_other_agents::agent_runtime::AgentRuntime;

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct InvalidArguments(pub(crate) String);

/// How many sessions `list` returns by default.
//
// One screenful a model reads at once: 20 entries of about 200 bytes is
// about 4 KB, `read`'s default window.
const DEFAULT_LIST_LIMIT: usize = 20;
/// The most sessions one `list` returns: the daemon's own page limit for
/// its session catalog.
const MAX_LIST_LIMIT: usize = 1000;
/// `read`'s default window, in characters: the native `sessions` tool's.
const DEFAULT_READ_CHARS: usize = 4096;
/// `read`'s largest window: rho's default tool output limit
/// (`rho_tools::DEFAULT_MAX_OUTPUT_BYTES`).
const MAX_READ_CHARS: usize = rho_tools::DEFAULT_MAX_OUTPUT_BYTES;
/// How long `wait` waits when the call names no timeout.
const DEFAULT_WAIT_SECS: u64 = 30;
/// The longest one `wait` waits, under the hosts' own tool-call limits.
//
// Codex's default `tool_timeout_sec`, 60 s, is the smallest default among
// the hosts the docs cover; 50 s leaves the reply time to arrive. Remote
// hosts behind an HTTP time limit call again with the cursor.
pub(crate) const MAX_WAIT_SECS: u64 = 50;

/// The arguments of a `wait` on `session` up to `timeout_secs`, from
/// `cursor`, as a front end sends them to the core or to a remote.
pub(crate) fn wait_arguments(
    session: &SessionId,
    timeout_secs: u64,
    cursor: Option<&str>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut arguments = serde_json::Map::from_iter([
        ("session".to_owned(), session.as_str().into()),
        ("timeout_secs".to_owned(), timeout_secs.into()),
    ]);
    if let Some(cursor) = cursor {
        arguments.insert("cursor".to_owned(), cursor.into());
    }
    arguments
}

/// Params of `list`.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListParams {
    /// A linked machine's name, to list its sessions instead of this
    /// machine's, or `*` for this machine's and every linked machine's.
    #[serde(default)]
    pub(crate) machine: Option<String>,
    /// Only sessions in this workspace, an absolute path.
    #[serde(default)]
    pub(crate) workspace: Option<PathBuf>,
    /// Only sessions in this state.
    #[serde(default)]
    pub(crate) state: Option<JobState>,
    /// Only sessions opened this way: `agent` for one opened through
    /// session control, as this tool's `new` does, and `person` for any
    /// other, such as one opened from the TUI.
    #[serde(default)]
    pub(crate) opened_by: Option<Opener>,
    /// Leave out sessions in state `idle`: opened, and not prompted since.
    #[serde(default)]
    pub(crate) hide_idle: bool,
    /// The most sessions to return, most recently changed first: 20 when
    /// absent, at most 1000.
    #[serde(default)]
    pub(crate) limit: Option<NonZeroUsize>,
}

impl ListParams {
    pub(crate) fn limit(&self) -> Result<usize, InvalidArguments> {
        let limit = self.limit.map_or(DEFAULT_LIST_LIMIT, NonZeroUsize::get);
        if limit > MAX_LIST_LIMIT {
            return Err(InvalidArguments(format!(
                "list limit: limit {MAX_LIST_LIMIT}, asked {limit}"
            )));
        }
        Ok(limit)
    }

    /// Whether `job` passes the filters that need no path: `state`,
    /// `opened_by`, and `hide_idle`.
    pub(crate) fn keeps(&self, job: &JobSummary) -> bool {
        self.state.is_none_or(|state| job.state == state)
            && self
                .opened_by
                .is_none_or(|by| Opener::of(job.grant_limit.as_ref()) == by)
            && !(self.hide_idle && job.state == JobState::Idle)
    }
}

/// A runtime by its name, as an agent definition names it.
fn runtime<'de, D: Deserializer<'de>>(from: D) -> Result<Option<AgentRuntime>, D::Error> {
    Option::<String>::deserialize(from)?
        .map(|name| name.parse().map_err(D::Error::custom))
        .transpose()
}

/// Who opened a session, as far as the daemon records it. It keeps the
/// limit a session opened under, not the client that opened it, so this
/// tells the sessions session control started from the rest, and no more.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Opener {
    /// The session opened without a session-control limit, as one opened
    /// from a person's frontend or command does: the TUI, a web UI, `rho
    /// run --detach`. So does one a command opens from a session that has
    /// no limit itself, whoever ran the command, its own agent included.
    Person,
    /// The session opened under a session-control limit, which it keeps:
    /// `rho mcp serve` or the `sessions` tool started it, or a command run
    /// inside such a session did.
    Agent,
}

impl Opener {
    /// Who opened a session whose job has `limit`
    /// (`JobSummary::grant_limit`): an agent when it has one, as every
    /// session the core starts does, one level deeper than its caller.
    fn of(limit: Option<&rho_protocol::SessionGrant>) -> Self {
        match limit {
            Some(_) => Self::Agent,
            None => Self::Person,
        }
    }
}

/// Result of `list`.
#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
pub(crate) struct ListResult {
    pub(crate) sessions: Vec<SessionEntry>,
    /// Whether more sessions matched than `limit` let through.
    pub(crate) more: bool,
    /// The machines a list of every machine could not list, each with why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) unreachable: Vec<ListFailure>,
}

/// A machine a list of every machine could not list.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct ListFailure {
    pub(crate) machine: String,
    pub(crate) error: String,
}

/// One session, as `list` reports it.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub(crate) struct SessionEntry {
    pub(crate) session: SessionId,
    pub(crate) workspace: PathBuf,
    pub(crate) state: JobState,
    /// Where its turn stands in line for a slot of the agent budget while
    /// it is `queued`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) queue: Option<QueuePlace>,
    /// How many things on its surfaces wait for the person, whatever its
    /// state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) waiting: Option<u32>,
    /// Who opened the session, so a caller can find the ones a person
    /// started from the TUI among the ones agents started.
    pub(crate) opened_by: Opener,
    /// The session's title, once it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    /// Unix time, in seconds, of the session's last state change.
    pub(crate) updated_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
    /// The session whose agent started this one (#1714).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) parent: Option<SessionId>,
    /// The git worktree the session works in, with its branch (#1673).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) worktree: Option<SessionWorktree>,
}

impl SessionEntry {
    /// The entry for a session job, whose parent is the session `writers`
    /// says its parent job writes; `None` for a job that writes no session.
    /// Its title is the one the daemon follows while it has the session
    /// loaded, which starts as the saved one; else the one `saved` holds
    /// for it, which the entry takes.
    pub(crate) fn of_job(
        job: JobSummary,
        writers: &HashMap<JobId, SessionId>,
        saved: &mut HashMap<SessionId, String>,
    ) -> Option<Self> {
        let session = job.session?;
        Some(Self {
            opened_by: Opener::of(job.grant_limit.as_ref()),
            title: match job.live {
                Some(live) => live.title,
                None => saved.remove(&session),
            },
            parent: job.parent.and_then(|parent| writers.get(&parent).cloned()),
            session,
            workspace: job.workspace,
            state: job.state,
            queue: job.queue,
            waiting: job.waiting.map(|waiting| waiting.count),
            updated_at: job.updated_at,
            error: job.error,
            worktree: job.worktree,
        })
    }
}

/// Params of `read`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadParams {
    pub(crate) session: SessionId,
    /// The first character to return; 0 when absent. Pass the last read's
    /// `next_start` to page on.
    #[serde(default)]
    pub(crate) start: usize,
    /// The message to start at, instead of `start`: its id, or a few
    /// characters it ends in.
    /// Page on with `next_start` alone.
    #[serde(default)]
    pub(crate) from: Option<String>,
    /// How many characters to return: 4096 when absent, at most 64000.
    #[serde(default)]
    pub(crate) chars: Option<NonZeroUsize>,
}

/// Which characters of a transcript `read` returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Window {
    pub(crate) start: usize,
    chars: usize,
}

impl ReadParams {
    pub(crate) fn window(&self) -> Result<Window, InvalidArguments> {
        let chars = self.chars.map_or(DEFAULT_READ_CHARS, NonZeroUsize::get);
        if chars > MAX_READ_CHARS {
            return Err(InvalidArguments(format!(
                "read window: limit {MAX_READ_CHARS} characters, asked {chars}"
            )));
        }
        if self.from.is_some() && self.start > 0 {
            return Err(InvalidArguments(
                "a read takes `start` or `from`, not both".to_owned(),
            ));
        }
        Ok(Window {
            start: self.start,
            chars,
        })
    }
}

/// Result of `read`: characters `start..end` of the transcript's
/// `total_chars`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct ReadResult {
    pub(crate) session: SessionId,
    pub(crate) text: String,
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) total_chars: usize,
    /// Where the next page starts; absent on the last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) next_start: Option<usize>,
    /// Whose text it is, when that is not the person's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) note: Option<String>,
}

impl ReadResult {
    pub(crate) fn window(session: SessionId, transcript: &str, window: Window) -> Self {
        let total_chars = transcript.chars().count();
        let start = window.start.min(total_chars);
        let end = start.saturating_add(window.chars).min(total_chars);
        Self {
            session,
            text: transcript.chars().skip(start).take(end - start).collect(),
            start,
            end,
            total_chars,
            next_start: (end < total_chars).then_some(end),
            note: None,
        }
    }
}

/// Params of `new`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewParams {
    /// The machine to start it on, a linked machine's name; this machine
    /// when absent. Its workspace is then a path on that machine.
    #[serde(default)]
    pub(crate) machine: Option<String>,
    /// The session's workspace, an absolute path to an existing directory;
    /// for the agent `lead`, leave it out, and rho makes the lead a folder of
    /// its own.
    #[serde(default)]
    pub(crate) workspace: Option<PathBuf>,
    /// For `lead` on this machine: the projects it may work in, absolute
    /// paths to existing directories.
    #[serde(default)]
    pub(crate) projects: Vec<PathBuf>,
    /// The first prompt, which starts the session's first turn.
    pub(crate) prompt: String,
    /// The agent the session runs as, by id, one of the workspace's; the
    /// default agent when absent. Only an agent of rho's runtime, which
    /// `runtime` may run on Claude Code.
    #[serde(default)]
    pub(crate) agent: Option<String>,
    /// What runs the session: `rho`, the default, or `claude-cli`,
    /// `antigravity` or `devin` (a preview), which run it as that runtime's
    /// own agent, with its own tools, model and conversation, when `agent`
    /// is left out. Devin works on its own Devin Cloud VM. `claude-cli` also
    /// runs an `agent` that adds instructions to rho's, names no model of its
    /// own, such as `lead`, without the tools it lists that it can't have
    /// there. `model` is then left out.
    // A plain string in the schema, so that it holds nobody to the runtimes
    // this text names: text for models leaves Kiro out while it is a
    // preview, so no agent starts it unasked, and one told to use it still
    // can.
    #[serde(default, deserialize_with = "runtime")]
    #[schemars(with = "Option<String>")]
    pub(crate) runtime: Option<AgentRuntime>,
    /// The model, as `provider/model` or a model id one provider alone
    /// offers; when absent, the agent's own when it names one, else the
    /// calling session's own for an agent that opens on it, else the one a
    /// person chose for the sessions the calling session starts, else the
    /// workspace's default.
    #[serde(default)]
    pub(crate) model: Option<String>,
    /// Options the agent of a session on another runtime than rho's opens
    /// it with, by the id of a select option it offers, such as Devin's
    /// `{"platform": "macos"}`; one left out keeps the agent's default.
    /// `rho/runtime/list` lists the ones a person chooses once a session
    /// showed them; any the agent offers may be set here.
    #[serde(default)]
    pub(crate) options: BTreeMap<String, String>,
    /// Work in a new git worktree on a new branch, so the session's edits
    /// cannot collide with other sessions': `true` for one of the
    /// workspace's repository, or, for a workspace in no repository that
    /// holds several, a list of the ones to add a worktree of, by their
    /// folders relative to it, such as `["api", "src/web"]`. The branch starts from `origin`'s
    /// default branch, fetched first, or from `HEAD` when there is no
    /// `origin`, the fetch fails or takes over 30 seconds, or
    /// `git.worktree_from_remote` is off. The daemon removes the worktree
    /// once it is clean, merged, not locked, and unused for a day, keeps the
    /// branch, and adds the worktree back if the session reopens; one with
    /// unmerged work stays. The worktrees of repositories listed, each at
    /// `<workspace>/<repo>` or `<workspace>/src/<repo>`, are all on one
    /// branch, under one folder the session works in that holds each at the
    /// same place; there `true` takes the one repository the workspace
    /// holds, and is refused with their names when it holds several.
    /// Two checkouts of one repository are refused too: they would make the
    /// same branch.
    #[serde(default)]
    pub(crate) worktree: WorktreeAsk,
}

impl NewParams {
    /// How the session runs, as an approval says it beside the workspace and
    /// the prompt: `In a new git worktree of each of 2 repositories, as agent
    /// "lead", with model "m": "api", "src/web"`. `None` when the call leaves
    /// it all to the defaults. Two calls that differ in any of it read apart.
    ///
    /// The caller's words are quoted and escaped, so none passes for rho's.
    /// The repositories come last and their number first, so a long list
    /// that is cut hides neither how many there are nor the rest.
    pub(crate) fn setup(&self) -> Option<String> {
        // Every field, so that a new one is named here too, or left out on
        // purpose: the approval names these three already.
        let Self {
            machine: _,
            workspace: _,
            projects,
            prompt: _,
            agent,
            runtime,
            model,
            options,
            worktree,
        } = self;
        let worktree_of = match worktree {
            WorktreeAsk::Wanted(false) => None,
            WorktreeAsk::Wanted(true) => Some(
                "in a new git worktree of the folder's repository, or of the one it holds"
                    .to_owned(),
            ),
            WorktreeAsk::Repos(repos) if repos.len() == 1 => {
                Some("in a new git worktree of one repository".to_owned())
            }
            WorktreeAsk::Repos(repos) => Some(format!(
                "in a new git worktree of each of {} repositories",
                repos.len()
            )),
        };
        let parts: Vec<String> = [
            worktree_of,
            agent.as_ref().map(|agent| format!("as agent {agent:?}")),
            runtime.map(|runtime| format!("on runtime {runtime}")),
            model.as_ref().map(|model| format!("with model {model:?}")),
            (!options.is_empty()).then(|| format!("with options {options:?}")),
            (!projects.is_empty()).then(|| format!("with projects {projects:?}")),
        ]
        .into_iter()
        .flatten()
        .collect();
        if parts.is_empty() {
            return None;
        }
        let mut setup = parts.join(", ");
        setup[..1].make_ascii_uppercase();
        if let named @ [_, ..] = worktree.repos() {
            let named: Vec<String> = named.iter().map(|repo| format!("{repo:?}")).collect();
            setup.push_str(&format!(": {}", named.join(", ")));
        }
        Some(setup)
    }
}

/// What `new`'s `worktree` asks for: a worktree or none, or a worktree of
/// the repositories it names in a folder of them.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(untagged)]
pub(crate) enum WorktreeAsk {
    Wanted(bool),
    Repos(Vec<String>),
}

impl Default for WorktreeAsk {
    fn default() -> Self {
        Self::Wanted(false)
    }
}

impl WorktreeAsk {
    /// Whether it asks for a worktree.
    pub(crate) fn wanted(&self) -> bool {
        match self {
            Self::Wanted(wanted) => *wanted,
            Self::Repos(_) => true,
        }
    }

    /// The repositories it names, none for `true`.
    pub(crate) fn repos(&self) -> &[String] {
        match self {
            Self::Wanted(_) => &[],
            Self::Repos(repos) => repos,
        }
    }
}

/// Result of `new`: the session runs its first turn.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub(crate) struct NewResult {
    /// The session, qualified as `<machine>:<id>` on another machine.
    pub(crate) session: SessionId,
    /// The workspace the call named, or the folder rho made for a lead.
    pub(crate) workspace: PathBuf,
    /// The worktree the session works in, for a call that asked for one:
    /// its branch, its directory, and the workspace it was added from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) worktree: Option<SessionWorktree>,
}

/// Params of `prompt`. Its message is `prompt`, as `new`'s and `steer`'s
/// are, so every action that sends a message names it the same way.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PromptParams {
    pub(crate) session: SessionId,
    /// The message, which queues or starts the session's next turn or
    /// joins its running one.
    // NEXT_MAJOR(rho mcp serve): drop the `text` alias of `prompt` and `steer`'s `prompt`.
    #[serde(alias = "text")]
    pub(crate) prompt: String,
}

/// Result of `prompt`: the session has the message.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub(crate) struct PromptResult {
    pub(crate) session: SessionId,
    /// What the message did; absent in results of rho before a prompt could
    /// join a turn, when each started one.
    #[serde(default)]
    pub(crate) turn: PromptedTurn,
    /// Whether the session waits for an answer or approval. The message
    /// does not answer it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) waiting_for_input: bool,
}

/// What a `prompt` did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PromptedTurn {
    /// Older daemons waited for the session's next turn to start.
    #[default]
    Started,
    /// The daemon accepted the message without waiting for the turn to start.
    Queued,
    /// It joined the running turn, which reads it at its next model
    /// request.
    Joined,
}

/// Params of `steer`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SteerParams {
    pub(crate) session: SessionId,
    /// Input for the running turn's next model request.
    // NEXT_MAJOR(rho mcp serve): drop the `text` alias of `steer`'s and `prompt`'s `prompt`.
    #[serde(alias = "text")]
    pub(crate) prompt: String,
}

/// Result of `steer`: the running turn took the input.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub(crate) struct SteerResult {
    pub(crate) id: SteerId,
    pub(crate) session: SessionId,
}

/// Params of `cancel`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CancelParams {
    pub(crate) session: SessionId,
}

/// Result of `cancel`: the turn in progress, if any, was asked to stop.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub(crate) struct CancelResult {
    pub(crate) session: SessionId,
}

/// Params of `answer`: answers to a question that a session the caller
/// started asks, or `decline`. Never an approval's answer: those wait for a
/// person.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct AnswerParams {
    /// The session whose question this answers.
    pub(crate) session: SessionId,
    /// The question's `id`, from the `inputs` that `wait` returned.
    pub(crate) request: InputRequestId,
    /// The answers, by question `id`: the `label` or `value` of each choice
    /// picked, one for a question whose `selection` is `one`, or your own
    /// text where the question has `allow_other`. To decline, leave it out
    /// and set `decline: true`.
    #[serde(default)]
    pub(crate) answers: Option<BTreeMap<String, Vec<String>>>,
    /// Decline to answer the questions, instead of giving `answers`.
    #[serde(default)]
    pub(crate) decline: bool,
}

impl AnswerParams {
    /// The answer the call gives: its `answers`, or a decline.
    pub(crate) fn answer(&self) -> Result<QuestionAnswer, InvalidArguments> {
        match (&self.answers, self.decline) {
            (Some(answers), false) => Ok(QuestionAnswer::Answers {
                answers: answers.clone(),
            }),
            (None, true) => Ok(QuestionAnswer::Decline),
            (Some(_), true) | (None, false) => Err(InvalidArguments(
                "`answer` takes either `answers` or `decline: true`".into(),
            )),
        }
    }
}

/// Result of `answer`: the question's asker has the answer.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct AnswerResult {
    pub(crate) session: SessionId,
}

/// The result of an action on one session, with the session's title as it
/// is once the action ran, so whoever reads the result, a model or a card,
/// can name the session without a `list`. Absent before the session's first
/// title, and when looking it up failed.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub(crate) struct Titled<T> {
    #[serde(flatten)]
    pub(crate) result: T,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
}

/// Params of `wait`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WaitParams {
    pub(crate) session: SessionId,
    /// How long to wait, in seconds: 30 when absent, at most 50.
    #[serde(default)]
    pub(crate) timeout_secs: Option<u64>,
    /// The `cursor` the last `wait` on this session returned, to resume
    /// after what it saw.
    #[serde(default)]
    pub(crate) cursor: Option<String>,
}

impl WaitParams {
    pub(crate) fn timeout(&self) -> Result<Duration, InvalidArguments> {
        let secs = self.timeout_secs.unwrap_or(DEFAULT_WAIT_SECS);
        if secs > MAX_WAIT_SECS {
            return Err(InvalidArguments(format!(
                "wait timeout: limit {MAX_WAIT_SECS} s, asked {secs} s; call again with the cursor to wait longer"
            )));
        }
        Ok(Duration::from_secs(secs))
    }

    pub(crate) fn cursor(&self) -> Result<Option<Cursor>, InvalidArguments> {
        self.cursor.as_deref().map(parse_cursor).transpose()
    }
}

/// Result of `wait`. A hub reads it back from a remote's `wait`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub(crate) struct WaitResult {
    pub(crate) session: SessionId,
    pub(crate) state: JobState,
    /// Whether the session is done for now: it settled, with no turn under
    /// way and none the daemon will start for its background work, or it
    /// waits for a person to answer `inputs`. False with a turn that ended
    /// means background work is still due.
    pub(crate) done: bool,
    /// Where the turn stands in line for a slot of the agent budget while
    /// it is `queued`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) queue: Option<QueuePlace>,
    /// How the last turn ended, the final answer included, once it ended,
    /// even while `done` is false. It is final once `done` is true; until
    /// then a later turn, such as one the daemon starts to deliver
    /// background results, may replace it on the next `wait`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) outcome: Option<TurnOutcome>,
    /// The turn `state` is of: the one under way, or the last one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) turn: Option<TurnId>,
    /// What the turn or the session's subagents wait on a person for. A
    /// person answers these from a rho frontend. The session that started
    /// this one may answer a question with `answer`; no session-control
    /// action answers an approval or a plan approval.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) inputs: Vec<InputRequest>,
    /// Pass to the next `wait` on this session to resume after what this
    /// one saw; absent when it saw nothing to resume after.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<String>,
}

/// A cursor as `wait` hands it out: `<stream>:<seq>`.
pub(crate) fn format_cursor(cursor: &Cursor) -> String {
    format!("{}:{}", cursor.stream, cursor.seq.0)
}

pub(crate) fn parse_cursor(text: &str) -> Result<Cursor, InvalidArguments> {
    let invalid = || InvalidArguments(format!("cursor {text:?} is not one `wait` returned"));
    let (stream, seq) = text.rsplit_once(':').ok_or_else(invalid)?;
    let seq = seq.parse().map_err(|_| invalid())?;
    if stream.is_empty() {
        return Err(invalid());
    }
    Ok(Cursor {
        stream: StreamId::new(stream),
        seq: Seq(seq),
    })
}

#[cfg(test)]
#[path = "params_tests.rs"]
mod tests;
