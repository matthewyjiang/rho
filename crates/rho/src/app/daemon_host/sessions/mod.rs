//! The sessions the daemon hosts, prompted turn by turn, whose turns run in
//! the daemon and outlive the client that sent them.
//!
//! A loaded session owns its [`SessionRuntime`] and the [`SessionHandle`]
//! that cancels and steers it without waiting for the turn, and its turns
//! are one job in the registry. Requests name the session by its session
//! id. A prompt or an attach for a saved session the daemon has not loaded,
//! such as one an earlier daemon ran or one the TUI saved, reopens it from
//! its file in its own workspace, recording its turns on the session's last
//! job (#1661). The session that started another may answer its questions,
//! never its approvals; see [`answer_question`]. Cancel, steer, unsteer,
//! answer, hold, and configure never
//! load a session: one that is not loaded has no turn to act on, and a
//! client attaches before it changes settings. A steer answers with its id,
//! which a client withdraws it by; see [`steer`]. A prompt answers with its
//! turn's id, which the turn's states and end carry, and may name a key
//! that makes sending it again safe; see [`start`].
//!
//! A session whose host runs its children as its own threads (T3 Code) is
//! woken through that host once background work that outlived its turn
//! finishes; see [`t3_wake`]. Its clients hear whether it is settled, with
//! no turn under way and none the daemon or its host will start for work it
//! waits on; see [`settle`].
//!
//! Clients attach to a loaded session ([`feed`]) or read without loading
//! ([`observe`], [`child_feeds`]). Settings apply between turns ([`configure`])
//! except for future children ([`choices`]). Idle sessions unload or, if
//! unsaved, disappear ([`unload`]). See [`catalog`] for saved sessions.
//!
//! Once the daemon starts stopping, or restarting in place (#1713), it
//! refuses new sessions and prompts and detaches every client, telling it
//! which; then it stops the turns under way, waits for them to save, and
//! records them interrupted; see [`stop`]. The daemon a restart re-executes
//! continues those turns as clients attach again; see [`restart_resume`].

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};

use rho_protocol::{RpcError, TurnOutcome};
use rho_sdk::{CancellationToken, SessionId};

use super::{
    jobs::{Admission, JobEvent, JobId, JobRecord, JobRegistry, Keeping, SessionJob, TurnEnd},
    subagents::Subagents,
    wire::state_event,
};
use crate::app::{
    mesh::addressed::Addressed, pull_requests::ForgeRegistry, session_events::LiveEvents,
    session_runtime::SessionHandle, triggers::Triggers,
};
use engine::Engine;
use errors::{being_deleted, ended_early, stopping, writing};
use opening::EngineParts;
use owner::Owner;

/// How many bytes the list a one-message answer carries may take: a
/// message less what wraps the list, the JSON-RPC envelope and id, a
/// history page's `earlier` entry id and the brackets, about 150 bytes
/// together, with room to spare.
const ANSWER_LIMIT: usize = rho_protocol::MAX_LINE_BYTES - 4 * 1024;

mod acp_asks;
mod acp_background;
mod acp_instructions;
mod acp_steer;
mod acp_tools;
mod acp_turns;
mod agent_activity;
mod agent_fit;
mod answer;
mod answer_question;
mod attach;
mod awaited;
mod background;
mod background_history;
mod bot;
mod bot_approvals;
mod bot_chat;
mod bot_turns;
mod browser;
#[cfg(feature = "browser")]
mod browser_drive;
#[cfg(feature = "browser")]
mod browser_watch;
mod budget;
mod cache_warm;
mod cancel;
mod capabilities;
mod catalog;
mod child_feeds;
mod child_questions;
mod choices;
mod clear;
mod commands_refresh;
mod configure;
mod cost;
mod dropped_folder;
mod engine;
mod engine_replay;
mod errors;
mod evidence;
mod feed;
mod forget;
mod fork;
mod grant;
mod guest;
mod handoff;
#[cfg(test)]
mod handoff_test_support;
mod held_context;
mod held_questions;
mod history;
mod hold;
mod hooks;
mod host_prompt;
mod idle_wake;
mod inputs;
mod inspect;
mod job_record;
mod kept_loaded;
mod keyed_locks;
mod last_turn;
mod limit;
mod line;
mod locate;
mod lost_wake;
mod marks;
mod mcp;
mod mcp_reload;
mod mode_cap;
mod new;
mod next_turn;
mod observe;
mod open;
mod open_agent;
mod open_count;
mod open_failed;
mod opening;
mod options;
mod owner;
mod peer_hops;
mod peer_wake;
#[cfg(test)]
mod persistent_tests;
mod processes;
mod prompt_keys;
mod pull_request_wake;
mod pull_requests;
mod push;
mod queue;
mod queued;
mod remote_notices;
mod reopen;
mod restart_notice;
mod restart_resume;
mod run_services;
mod runtime_modes;
mod runtime_switch;
mod search;
mod secret_answer;
mod self_questions;
mod sent_by;
mod settle;
mod setup;
mod start;
mod started_agent;
mod steer;
mod steer_keys;
mod stop;
mod store;
mod suggestion;
mod surfaces;
mod t3_wake;
#[cfg(test)]
mod test_events;
#[cfg(test)]
mod test_push;
#[cfg(test)]
mod test_sessions;
mod tool_output;
mod tool_sources;
mod transcript;
mod tree;
mod triggers;
mod turn;
mod unattended;
mod unload;
mod unloaded;
pub(super) mod uploads;
mod waiting;
mod workflows;
mod worktree;
mod worktree_delete;
mod worktree_folder;
mod worktree_repos;
mod worktree_used;

use super::settings::ConfigStore;
use background::SessionBackground;
use browser::watch_browser;
use cache_warm::KeepWarm;
pub(super) use child_feeds::{ChildFeeds, ChildStream};
use child_questions::ChildQuestions;
use feed::{attach_response, Feed, ResumeFrom};
use grant::OpenWith;
pub(super) use guest::GuestInstalls;
use hold::{Held, Hold};
use idle_wake::IdleWatch;
use inputs::Inputs;
use job_record::{JobOpening, SessionJobRecord};
pub(super) use limit::SessionLimit;
pub(super) use new::{Opener, RemoteStarter};
use open::OpenedSession;
pub(super) use open::{session_environment, Workspace};
use open_failed::open_failed;
pub(super) use prompt_keys::KeyDigest;
use prompt_keys::PromptKeys;
pub(super) use queue::Asker;
use queued::Queued;
use reopen::FirstTurn;
use reopen::ReopenLocks;
use restart_notice::RestartNotices;
use restart_resume::RestartResumes;
pub(super) use runtime_modes::new_session_modes;
use self_questions::OwnQuestions;
use start::Entered;
use t3_wake::{T3Wake, WakeDir};
pub(in crate::app) use turn::DAEMON_COMMANDS;
use turn::{DaemonTurn, PromptStart, TurnLimit, TurnTask};
pub(super) use unattended::{OpenedFor, SavedOpening};
use unload::Residency;
pub(in crate::app) use unload::UNLOAD_IDLE_AFTER;
pub(super) use worktree::{worktree_stale, Pass, Prune};

/// Every session the daemon has loaded, and the job registry that records
/// their turns.
pub(super) struct Sessions {
    jobs: Arc<JobRegistry>,
    /// Lock order: a session's turn lock, then this; never the reverse.
    loaded: Mutex<HashMap<SessionId, Arc<LoadedSession>>>,
    choices: choices::Transactions,
    /// The sessions being opened (see [`open_count`]).
    open_count: open_count::OpenCount,
    /// The saved sessions being reopened, one at a time each, and those the
    /// idle unload or a delete is tearing down, which a reopen waits for. A
    /// delete holds a session's until its files are gone, so a reopen then
    /// finds nothing saved.
    reopening: ReopenLocks,
    /// Reads of unloaded sessions' trees, one at a time each; no other
    /// session lock is taken under one.
    tree_reads: tree::FileReads,
    uploads: uploads::Batches,
    /// The daemon-wide budget the sessions' subagents share, and their jobs.
    subagents: Subagents,
    /// The daemon's settings, which sessions open and turn with.
    settings: Arc<ConfigStore>,
    sharing: guest::Sharing,
    /// Cancelled once the daemon starts stopping ([`Self::begin_stop`]).
    stopping: CancellationToken,
    /// What the stop tells the clients it detaches, set before `stopping`
    /// is cancelled.
    stop_told: std::sync::OnceLock<rho_protocol::DetachReason>,
    /// Read-held from each idle unload decision through its teardown, and
    /// through each delete or prune of a worktree; the stop write-locks it
    /// to wait for them.
    unloading: tokio::sync::RwLock<()>,
    /// The daemon's Rho home, whose saved sessions [`marks`] marks.
    rho_home: PathBuf,
    /// The folders the daemon made for sessions (see [`dropped_folder`]).
    made_folders: Arc<super::machine_fs::MadeFolders>,
    /// Where the sessions' T3 wake watchers keep their files (see
    /// [`t3_wake`]).
    wakes: WakeDir,
    /// The folder the daemon adds the worktrees sessions ask for in.
    worktrees: worktree::Folders,
    /// This, for the tasks that start a turn on their own (see
    /// [`idle_wake`]).
    myself: Weak<Sessions>,
    /// The sessions whose turn the restart that ran this daemon interrupted,
    /// which continue once a client attaches (see [`restart_resume`]).
    restart_resumes: RestartResumes,
    /// The sessions that reported and wait on unmerged pull requests, as
    /// the daemon started, whose starters are yet to hear of them (see
    /// `restart_notice`).
    restart_notices: RestartNotices,
    /// Signals each time the models clients may pick may have changed
    /// (see [`Self::models_changed`]).
    model_lists: tokio::sync::watch::Sender<()>,
    /// The environment of the user's login shell, which a session no client
    /// opens runs in (see [`unattended`]).
    login: Arc<crate::daemon::user_login::UserLogin>,
    /// The daemon's pull request service (see [`pull_request_wake`]).
    pull_requests: pull_request_wake::PullRequestWake,
    /// The machine's triggers, whose clock [`triggers`] runs.
    triggers: Triggers,
    /// The messages that wait in each session (see [`queue`]).
    queues: queue::Queues,
    /// The machine's bot (see [`bot`]).
    bot: Option<crate::app::bot::Bots>,
    /// Each session's ended background work (see [`background_history`]).
    background_history: background_history::BackgroundHistory,
    /// Told as a person sets whether projects' hooks are trusted.
    hooks_trust_set: tokio::sync::Notify,
    /// Told when sessions may be gone that the daemon did not forget (see
    /// [`forget`]).
    deleted_elsewhere: tokio::sync::Notify,
    /// Told when deleted sessions may have text to clear (see [`clear`]).
    to_clear: tokio::sync::Notify,
    /// The browser the daemon's sessions share; `None` in a build without
    /// it.
    browsers: Option<Arc<crate::browser::Browsers>>,
    /// The background build of the sessions search index (see [`search`]).
    index_build: search::IndexBuild,
    /// Push notifications, which the sessions' waiting spells schedule;
    /// off until push is set up.
    push: Arc<crate::app::push::Push>,
    /// The calls each session has yet to take in turn, in the order the
    /// daemon read them (see [`line`]).
    lines: line::Lines,
    /// The sessions its sessions started on linked machines, once the
    /// daemon's mesh handed them over ([`Self::list_remote_children`]).
    remote_children: std::sync::OnceLock<crate::app::mesh::children::RemoteChildren>,
    /// Write-held by a test to hold each change before it joins its
    /// session's queue, as a change slow to get there would be.
    #[cfg(test)]
    hold_changes: tokio::sync::RwLock<()>,
}

/// A session this daemon loaded.
struct LoadedSession {
    choice: Arc<choices::Local>,
    /// The session's id, which its usage is recorded under in the usage
    /// ledger.
    id: SessionId,
    /// The job that records the session's turns, in `jobs`.
    job: JobId,
    jobs: Arc<JobRegistry>,
    /// What runs the session's turns. Held by the turn under way and by the
    /// change applying; taken when the daemon stops. Fair, so turns and
    /// changes take it in the order they joined its queue, which each does
    /// under the turn lock (see [`Queued`]).
    engine: Arc<tokio::sync::Mutex<Option<Engine>>>,
    /// What runs the session, which never changes while it is loaded: read
    /// without the engine's lock, which a turn holds.
    runtime: crate::agent::AgentRuntime,
    persistence: crate::session::SessionPersistence,
    /// Where a steer reaches the running turn of an agent of another
    /// runtime.
    acp_steers: acp_steer::AcpSteers,
    /// The steers it took under an idempotency key (see [`steer_keys`]).
    steer_keys: steer_keys::SteerKeys,
    handle: SessionHandle,
    /// The config the session's turns read: the one it opened with, which
    /// each turn brings up to date (see [`next_turn`]).
    config: Mutex<next_turn::SessionConfig>,
    /// The daemon's settings, which each turn reads the global config from.
    settings: Arc<ConfigStore>,
    /// The environment the session's children see, which each prompt
    /// replaces with its client's (#1659).
    environment: crate::session_environment::SessionEnvironment,
    /// The directory the session works in.
    workspace: PathBuf,
    /// The setup it opened with, kept to reopen it (see [`unattended`]).
    setup: rho_protocol::SessionSetup,
    /// The session whose delete takes it, which unloads it first, so the
    /// store can delete its file too.
    owner: Option<Owner>,
    /// The turn's cancel and the session's residency. A prompt's start, an
    /// attach, a turn's end, a cancel, and the idle unload are ordered by
    /// this lock.
    turn: Mutex<TurnSlot>,
    /// The messages that wait for a turn; the daemon's own once it adds the
    /// session (see [`queue`]).
    queue: Arc<queue::Queue>,
    /// The session's events, as attached clients follow them.
    feed: Feed,
    /// The session's way to the daemon's browser, when the daemon has one,
    /// whose changes [`browser`] reports to the feed.
    browser: Option<crate::browser::SessionBrowser>,
    /// The agent budget's say over its turns' model requests (see
    /// `budget.rs`).
    model_slot: Arc<budget::ModelSlot>,
    /// Shared inventory handles; reads never wait for the active turn.
    mcp: Mutex<crate::app::session_mcp::SessionMcp>,
    /// What the command menu is listed again from without the runtime,
    /// and which listing the feed shows (see [`commands_refresh`]); `None`
    /// for an agent of another runtime, which lists its own. Locked while a
    /// listing reaches the feed, so an older one never replaces a newer.
    command_menu: Mutex<Option<commands_refresh::CommandListing>>,
    /// The session's background processes, workflow runs and subagents;
    /// reads never wait for the active turn (see [`background`]).
    background: SessionBackground,
    /// Turns the runtime's events into the feed's; only the turn under way
    /// and its steers use it, each briefly and never across an await.
    live: Mutex<LiveEvents>,
    /// The input requests the turn under way and the session's subagents
    /// have open (#1660).
    inputs: Mutex<Inputs>,
    /// The watchers that wake the idle session through its host, present
    /// exactly when its host wakes it (see [`t3_wake`]). Only turns, which
    /// take the runtime one at a time, lock it.
    wake: Option<tokio::sync::Mutex<T3Wake>>,
    /// The session's side of the watcher that starts a turn when its
    /// background work finishes idle, when its client asked for that (see
    /// [`idle_wake`]).
    idle_wake: Option<IdleWatch>,
    /// Set once the daemon or the session's host will not wake the session
    /// for the work it waits on, though that work holds a result, so the
    /// session settles; cleared as a turn starts. Only [`settle`]'s methods
    /// (`give_up_waking`, `mark_wake_given_up`, `rearm_wake`) touch it.
    wake_gave_up: AtomicBool,
    /// Set once a client asked that the session's results wait for its next
    /// turn ([`rho_protocol::SESSION_BACKGROUND_HOLD`]): the daemon starts
    /// no turn to deliver them (see [`idle_wake`]), and its background work
    /// keeps it loaded no longer (see [`unload`]); cleared as a turn starts.
    /// Only [`settle`]'s methods touch it.
    wake_held: AtomicBool,
    /// Set while the prompt that reopened the session has yet to start its
    /// turn, which takes the session's results (see
    /// [`LoadedSession::hold_wake_for_prompt`]).
    wake_held_for_prompt: AtomicBool,
    /// Whether a prompt reopened it, rather than a client or the daemon: a
    /// client whose setup it has may be gone (see [`restart_resume`]).
    reopened_by_prompt: bool,
    /// It as a session of the machine's bot; `None` for any other (see
    /// [`bot_turns`] and [`bot_chat`]).
    bot: Option<crate::app::bot::BotSession>,
    /// What a session on Claude Code runs on, for one its agent starts on
    /// the same; `None` on another runtime.
    claude_model: std::sync::Mutex<Option<started_agent::ClaudeModel>>,
    /// Whether a turn of a session an agent runs started its agent's work,
    /// which opened the agent's session on its runtime options
    /// (`AcpTurns::turn_started`), as its clients are told
    /// ([`capabilities::SessionEngine`]).
    turn_started: AtomicBool,
    /// The session's side of the watcher that takes its subagents'
    /// questions, when a person can be asked (see [`child_questions`]).
    child_questions: Option<ChildQuestions>,
    /// The session's side of the watcher that takes the questions it asks
    /// without waiting, when it reports to its starter (see
    /// [`self_questions`]).
    own_questions: Option<OwnQuestions>,
    /// The session's side of the watcher that keeps its provider prompt
    /// cache warm, when its `process` tool offers that (see
    /// [`cache_warm`]).
    cache_warm: Option<KeepWarm>,
    /// Prompt context no model turn has sent yet (see [`held_context`]).
    held_context: Mutex<crate::app::prompt_content::PromptContext>,
    /// The notices of the turns this session starts in other sessions, and
    /// what its turn under way owes the session that started it (see
    /// [`peer_wake`]).
    peer_wake: peer_wake::PeerWake,
    /// Where its waiting spells go to push, set once the
    /// daemon loads it; a test's session has none (see [`push`]).
    push: std::sync::OnceLock<push::SessionPush>,
}

/// The state a session's turn lock guards.
struct TurnSlot {
    guest: Option<CancellationToken>,
    /// The turn a guarded steer can reach, from start through finish.
    active: Option<rho_protocol::TurnId>,
    /// The cancel of the session's current or last turn. A prompt replaces
    /// it as its turn starts, and a cancel trips it and the session's
    /// handle, so a cancel never reaches a turn it did not see start. A
    /// turn that arms a T3 wake watcher replaces it once more as its run
    /// ends, so a later cancel still reaches its host calls.
    cancel: CancellationToken,
    /// Whether a client stopped the session's current or last turn, which
    /// held the queue as it was then (see [`queue`]).
    stopped: bool,
    /// What the session's current or last turn runs, which decides what a
    /// prompt sent while it runs does. A prompt sets it as its turn starts.
    kind: TurnKind,
    /// The turns prompts naming a key started, which a prompt sent again
    /// with the key answers as (see [`prompt_keys`]).
    keys: PromptKeys,
    /// Whether the session is in use, idle, or unloaded, as the idle unload
    /// tracks it.
    residency: Residency,
    /// What keeps it loaded, as the idle unload's sweeps found it.
    kept: kept_loaded::KeptLoaded,
    /// What holds the session, if anything: neither a delete nor the idle
    /// unload takes a held session. Set and freed by [`Held`].
    hold: Option<Hold>,
    /// How many approved plans have switched the session's permission mode.
    /// The approval names the implementation turn's mode, so a mode change
    /// still waiting for the runtime when one lands is dropped (see
    /// `configure`).
    plan_switches: u64,
    /// How many turns prompts have started.
    prompts: u64,
    /// The prompted turn, as `prompts` counted it, whose `/compact` last
    /// reduced the conversation, which a
    /// [`rho_protocol::SessionChange::ModelAfterCompaction`] waits for.
    compacted_prompt: Option<u64>,
}

/// What a session's turn runs, as far as a prompt sent meanwhile goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TurnKind {
    /// A prompt: one sent meanwhile is refused as busy.
    Prompt,
    /// A T3 wake watcher's wait (see [`t3_wake`]), which the watch sets: one
    /// sent meanwhile, as T3 Code sends once restarted after its `rho acp`
    /// was killed, cancels the wait and runs once it ended, resuming it.
    WakeWait,
}

/// Times out input request `id` of `session` after `after`, unless the
/// request closed or was held by then, or the daemon dropped the session.
async fn time_out(session: Weak<LoadedSession>, id: rho_protocol::InputRequestId, after: Duration) {
    tokio::time::sleep(after).await;
    if let Some(session) = session.upgrade() {
        session.change_inputs(|inputs| inputs.time_out(id));
    }
}

/// Whether a session being added is new to the daemon or one it reopened,
/// which decides what tearing down a refused add leaves saved.
#[derive(Clone, Copy)]
enum Freshness {
    New,
    Reopened,
}

impl LoadedSession {
    /// A session opened as `opened`, whose turns are recorded on `job` in
    /// `jobs`: a new job for a new session, the last one for a reopened one.
    /// Its feed is its [`opening_feed`]. Its T3 wake watchers, when its host wakes it, keep their files in
    /// `wakes`.
    fn new(
        job: &JobRecord,
        jobs: Arc<JobRegistry>,
        opened: OpenedSession,
        auths: &[String],
        wakes: &WakeDir,
        settings: &Arc<ConfigStore>,
    ) -> Self {
        let OpenedSession {
            freshness: _,
            local_starter,
            engine,
            config,
            global,
            environment,
            setup,
            owner,
            held_context,
            browser,
            model_slot,
        } = opened;
        let parts = match engine {
            Engine::Rho(runtime) => EngineParts::rho(runtime, job, &config, auths, wakes),
            Engine::Acp(turns) => EngineParts::acp(turns, job, settings.agent_path()),
        };
        // A reopened session's ids go on from where its last load's left off.
        let inputs = Inputs::new(
            config.questionnaire.expiry.duration(),
            job.next_input_request,
        );
        let steer_keys = steer_keys::SteerKeys::loaded(job);
        let job = job.id.clone();
        let EngineParts {
            wake,
            idle_wake,
            cache_warm,
            peer_wake,
            child_questions,
            own_questions,
            handle,
            live,
            mcp,
            command_menu,
            background,
            feed,
            keys,
            engine,
        } = parts;
        let runtime = engine.runtime();
        let bot = bot::session_of(&engine);
        let (turn_started, claude_model) = match &engine {
            Engine::Rho(_) => (false, None),
            Engine::Acp(turns) => (turns.turn_started(), turns.claude_model()),
        };
        feed.seed_engine(capabilities::SessionEngine {
            runtime,
            adapter: super::runtimes::adapter(runtime, &environment.current()),
            turn_started,
        });
        Self {
            id: engine.session_id().clone(),
            choice: Arc::new(choices::Local::new(local_starter, &engine)),
            runtime,
            acp_steers: acp_steer::AcpSteers::default(),
            steer_keys,
            wake,
            idle_wake,
            wake_gave_up: AtomicBool::new(false),
            wake_held: AtomicBool::new(false),
            wake_held_for_prompt: AtomicBool::new(false),
            reopened_by_prompt: false,
            bot,
            claude_model: std::sync::Mutex::new(claude_model),
            turn_started: AtomicBool::new(turn_started),
            cache_warm,
            push: std::sync::OnceLock::new(),
            held_context: Mutex::new(held_context),
            peer_wake,
            child_questions,
            own_questions,
            handle,
            persistence: engine.persistence(),
            workspace: engine.workspace_root().to_path_buf(),
            live: Mutex::new(live),
            mcp: Mutex::new(mcp),
            command_menu: Mutex::new(command_menu),
            background,
            queue: queue::Queue::detached(),
            feed,
            browser,
            model_slot,
            job,
            jobs,
            engine: Arc::new(tokio::sync::Mutex::new(Some(engine))),
            inputs: Mutex::new(inputs),
            config: next_turn::SessionConfig::new(config, global),
            settings: Arc::clone(settings),
            environment,
            setup,
            owner,
            turn: Mutex::new(TurnSlot {
                guest: None,
                active: None,
                cancel: CancellationToken::new(),
                stopped: false,
                kind: TurnKind::Prompt,
                keys,
                residency: Residency::InUse,
                kept: kept_loaded::KeptLoaded::default(),
                hold: None,
                plan_switches: 0,
                prompts: 0,
                compacted_prompt: None,
            }),
        }
    }

    /// Records that the turn, queued for capacity, has its slot: `running`
    /// from then on. Under the turn lock, as the turn's start and end are
    /// told (see `Sessions::start_turn`).
    fn admitted(&self) {
        let _turn = self.turn();
        self.record(JobEvent::Admitted);
    }

    /// Applies `event` to the session's job and tells attached clients the
    /// state it left the job in.
    fn record(&self, event: JobEvent) {
        self.feed.publish_change(|| {
            let moved = self
                .jobs
                .record(&self.job, event)
                .inspect_err(|error| {
                    tracing::warn!(job = %self.job, %error, "could not record a turn's progress");
                })
                .ok();
            ((), moved.map(|moved| state_event(&moved)))
        });
    }

    /// Records that turn `turn` ended as `end`, keeping `outcome` on the job
    /// for a later daemon to replay, and tells attached clients `outcome`,
    /// if any, then the state it left the job in, in one publish, so no
    /// client's replay holds one without the other (#1669). Any change to
    /// its background work goes first, so a client hears what the turn left
    /// running before it hears the turn end, and whether the session settled
    /// follows. A turn that owes the session that started this one a notice
    /// tells it then (see [`peer_wake`]).
    fn end_turn(&self, turn: rho_protocol::TurnId, outcome: Option<TurnOutcome>, end: TurnEnd) {
        self.report_background();
        // Before the job says it ended, which lets a trigger's next run start.
        self.background.tell_triggers(&turn, &end);
        // First, so a client that hears of the end has the count that stays.
        self.recount_waiting();
        // Where the questions this session holds go up, should it report
        // to its starter (see `held_questions`).
        let up = self.peer_wake.report_target();
        let note = match &outcome {
            Some(TurnOutcome::Answered { text, .. }) => Some(text.clone()),
            _ => None,
        };
        let word = self.jobs.word_of(&self.job);
        let left = self.background.left();
        // A daemon that stops ends every turn so: the holder did not leave
        // its questions, and their saved holders must outlive the stop.
        let passes_on = !matches!(end, TurnEnd::Interrupted);
        let told = self.peer_wake.ended(&end, outcome.as_ref(), word.as_ref());
        // A session that reports to another tells the session that prompted
        // the turn how it ended too, as no report (see `peer_wake`).
        let prompted = self.peer_wake.prompted(&end, outcome.as_ref());
        // Kept until the notice is delivered, so a daemon that ends first,
        // as one whose end interrupts this turn, tells it again as the
        // starter loads (see `peer_wake`).
        let starter = told.notice();
        self.keep_reports(told.reports);
        let ended = outcome
            .clone()
            .map(|outcome| rho_protocol::SessionEvent::TurnEnded {
                turn: turn.clone(),
                outcome,
            });
        self.feed.publish_change(|| {
            let moved = self
                .jobs
                .end_turn(&self.job, end, outcome, starter, told.word, left)
                .inspect_err(|error| {
                    tracing::warn!(job = %self.job, %error, "could not record a turn's end");
                })
                .ok();
            (
                (),
                ended
                    .into_iter()
                    .chain(moved.map(|moved| state_event(&moved))),
            )
        });
        self.tell_ended(&turn, told.owed, told.end);
        if let Some((owed, end)) = prompted {
            self.tell_ended(&turn, Some(owed), Some(end));
        }
        // What it owes another machine's session goes to that machine's
        // outbox (see `remote_notices`).
        self.hand_over_remote();
        // Whatever this turn left unanswered of the questions it held moves
        // on.
        if passes_on {
            self.pass_on_held(note, up);
        }
        self.report_activity();
    }

    fn live(&self) -> MutexGuard<'_, LiveEvents> {
        // A panic while mapping one event leaves the mapper as it was
        // between events, at worst missing that event's bookkeeping.
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn turn(&self) -> MutexGuard<'_, TurnSlot> {
        // Its fields are only ever replaced or cancelled whole, so a panic
        // cannot leave it half-changed.
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The turn lock of a request that uses the session, marked in use, or
    /// `None` once the idle unload took the session: the request looks it
    /// up again instead, which reopens it if it was saved.
    fn enter(&self) -> Option<MutexGuard<'_, TurnSlot>> {
        let mut turn = self.turn();
        turn.residency.mark_in_use().then_some(turn)
    }
}

impl Sessions {
    /// No sessions yet; their turns are recorded in `jobs`, they keep
    /// their T3 wake watchers' files under `rho_home`, the daemon's Rho
    /// home, and their pull requests are read through `forges`.
    /// `bot` is the machine's; none while that is off.
    fn with_bot(
        jobs: Arc<JobRegistry>,
        rho_home: &Path,
        forges: impl Into<ForgeRegistry>,
        bot: Option<crate::app::bot::Bots>,
    ) -> Arc<Self> {
        let stopping = CancellationToken::new();
        let subagents = Subagents::new(Arc::clone(&jobs), stopping.clone());
        crate::tools::queue_in_agent_budget(subagents.concurrency());
        let settings = Arc::new(ConfigStore::new(rho_home, subagents.concurrency()));
        let browsers = browser::service(rho_home, &settings);
        let forges = forges
            .into()
            .following(pull_requests::read_forges(&settings));
        let login = Arc::clone(forges.login());
        Arc::new_cyclic(|myself| Self {
            triggers: triggers::open(rho_home, myself, &jobs, &settings, &login),
            bot,
            myself: Weak::clone(myself),
            settings,
            subagents,
            queues: queue::Queues::open(&rho_home.join("daemon"), &jobs, Weak::clone(myself)),
            jobs,
            loaded: Mutex::default(),
            choices: choices::Transactions::default(),
            open_count: open_count::OpenCount::default(),
            reopening: ReopenLocks::default(),
            tree_reads: Default::default(),
            uploads: uploads::Batches::default(),
            sharing: guest::Sharing::default(),
            stopping,
            stop_told: std::sync::OnceLock::new(),
            unloading: tokio::sync::RwLock::new(()),
            rho_home: rho_home.to_path_buf(),
            made_folders: Arc::new(super::machine_fs::MadeFolders::new(rho_home)),
            wakes: WakeDir::in_home(rho_home),
            worktrees: worktree::Folders::new(rho_home),
            restart_resumes: RestartResumes::default(),
            restart_notices: RestartNotices::default(),
            model_lists: tokio::sync::watch::Sender::new(()),
            login,
            pull_requests: pull_request_wake::PullRequestWake::open(rho_home, forges),
            deleted_elsewhere: tokio::sync::Notify::new(),
            to_clear: tokio::sync::Notify::new(),
            background_history: background_history::BackgroundHistory::open(
                &rho_home.join("daemon"),
            ),
            hooks_trust_set: tokio::sync::Notify::new(),
            browsers,
            index_build: search::IndexBuild::default(),
            push: Arc::default(),
            lines: line::Lines::default(),
            remote_children: std::sync::OnceLock::new(),
            #[cfg(test)]
            hold_changes: tokio::sync::RwLock::new(()),
        })
    }

    /// What a session the daemon runs serves its tools from.
    fn run_services(&self) -> run_services::RunServices<'_> {
        run_services::RunServices {
            rho_home: &self.rho_home,
            pull_requests: &self.pull_requests,
            triggers: &self.triggers,
            bot: self.bot.as_ref(),
            background_history: &self.background_history,
            browsers: self.browsers.as_ref(),
        }
    }

    /// The daemon's settings.
    pub(super) fn settings(&self) -> &Arc<ConfigStore> {
        &self.settings
    }

    /// Push notifications, which the daemon host shares with the machine's
    /// `rho/device/push/reload`.
    pub(super) fn push(&self) -> &Arc<crate::app::push::Push> {
        &self.push
    }

    /// Whether the daemon has any session loaded.
    pub(super) fn any_loaded(&self) -> bool {
        !self.loaded().is_empty()
    }

    /// What `rho/job/list` reports of loaded session `session`'s job from
    /// its stream; `None` for a session the daemon has not loaded.
    pub(super) fn session_live(&self, session: &SessionId) -> Option<rho_protocol::JobLive> {
        let loaded = self.loaded().get(session).cloned()?;
        Some(loaded.feed.live())
    }

    /// The sessions' subagents: the daemon-wide budget and its queue.
    pub(super) fn subagents(&self) -> &Subagents {
        &self.subagents
    }

    /// Adds `opened`, whose turns are recorded as `job` says. Checked,
    /// recorded, and added under the lock the stop drains the sessions
    /// under, so a session opened while the daemon stops is shut down here,
    /// neither left running nor recorded. Its saved conversation is replayed
    /// before that lock, which every request takes.
    async fn add(
        &self,
        job: SessionJobRecord,
        opened: OpenedSession,
        first: FirstTurn,
    ) -> Result<Arc<LoadedSession>, RpcError> {
        let session = opened.engine.session_id().clone();
        self.keep_added_dirs(opened.engine.added_dirs().as_slice());
        let agent = opened.engine.job_agent();
        let compacts_quiet = bot::quiet_lifetime(&opened.engine);
        // A saved session may need a new job. Only the opening knows
        // whether a refusal must discard a newly created file.
        let fresh = opened.freshness;
        let (auths, tool_sources, spend) = match opened.engine.as_rho() {
            Some(runtime) => (
                options::available_auths(runtime.credentials()).await,
                runtime.tool_sources_loaded(),
                cost::Spend::recorded(&session).await,
            ),
            None => (Vec::new(), None, Default::default()),
        };
        let choices = self.choices.changes.lock().await;
        let mut entry = LoadedSession::new(
            job.job(),
            Arc::clone(&self.jobs),
            opened,
            &auths,
            &self.wakes,
            &self.settings,
        );
        entry.queue = self.queues.of(&session, entry.persistence);
        entry.forget_begun_messages(&self.jobs, job.job());
        entry.feed.seed_spend(spend);
        // Before its idle watcher starts.
        self.let_lost_wake(&entry).await;
        let cap = job.job().grant.scope.max_mode;
        let seeded = self.seed_choice(&entry, cap).await;
        match first {
            FirstTurn::Daemon => {}
            // Before its idle watcher starts.
            FirstTurn::Prompt => {
                entry.hold_wake_for_prompt();
                entry.reopened_by_prompt = true;
            }
        }
        let opening = JobOpening {
            agent,
            title: entry.feed.title(),
            reports_to: entry.peer_wake.reports_to().cloned(),
            opening: SavedOpening::of(&entry),
        };
        let refused = 'added: {
            let mut loaded = self.loaded();
            match seeded
                .and_then(|()| self.refuse_when_stopping())
                .and_then(|()| job.claim(&self.jobs, &session, opening))
            {
                Ok(()) => {
                    let entry = Arc::new(entry);
                    self.apply_settings_left(&entry);
                    let _ = entry.push.set(push::SessionPush::new(
                        Arc::clone(&self.push),
                        self.push_context(),
                    ));
                    loaded.insert(session, Arc::clone(&entry));
                    // Before its first activity: questions it waits on keep
                    // it from reading as settled.
                    let reopening = self.reopen_self_questions(&entry);
                    self.follow_waiting(&entry);
                    // Before any attach, so every replay ends with it.
                    entry.report_activity();
                    self.watch_idle_results(&entry);
                    self.watch_background(&entry);
                    watch_browser(&entry);
                    self.watch_cache_warm(&entry);
                    if let Some(shortest) = compacts_quiet {
                        entry.compact_when_quiet(shortest);
                    }
                    self.watch_child_questions(&entry);
                    if let Some(loaded) = tool_sources {
                        tool_sources::attach_when_loaded(&entry, loaded);
                    }
                    drop(loaded);
                    // Once `loaded` is free: it reads the loaded sessions.
                    self.watch_self_questions(&entry, reopening);
                    // Once `loaded` is free: it takes other sessions' turn
                    // locks.
                    self.tell_untold_ends(&entry);
                    entry.show_queue();
                    entry.look_at_queue();
                    return Ok(entry);
                }
                Err(error) => break 'added error,
            }
        };
        drop(choices);
        self.background_history.wake_failed(&entry.id);
        // Never added, so nothing else holds the runtime or queues on it.
        if let Some(engine) = Arc::into_inner(entry.engine).and_then(tokio::sync::Mutex::into_inner)
        {
            match fresh {
                Freshness::New => engine.discard_new().await,
                Freshness::Reopened => engine.shutdown().await,
            }
        }
        Err(refused)
    }

    fn loaded(&self) -> MutexGuard<'_, HashMap<SessionId, Arc<LoadedSession>>> {
        // The map is only inserted into, removed from, and drained, so a
        // panic cannot leave it half-changed.
        self.loaded.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The session `session` names, if it is one of this daemon's and
    /// loaded. Takes `loaded`, so not for a caller holding it.
    fn loaded_at(&self, session: &Addressed) -> Option<Arc<LoadedSession>> {
        let session = session.local()?;
        self.loaded().get(session).cloned()
    }
}

#[cfg(test)]
#[path = "restored_reopen_tests.rs"]
mod restored_reopen_tests;
