//! The tools of rho's that a daemon session serves the agent that runs it
//! on another runtime, over the ACP connection or, for agy and
//! Kiro, which take no such server there, a stdio bridge
//! ([`rho_other_agents::acp_runtime::agent_tools`]). Each call runs in the session as
//! the session's own tool call would: under its permission mode and its
//! hooks, with what needs approval and what a tool asks put to the person
//! as the session's input requests (see the daemon's `acp_asks.rs`).
//!
//! The tools live with the session, not the turn, as a Rho session's do:
//! its subagents, processes and browser tabs outlive the turn that started
//! them, and an allow for the session holds for its later turns. Each turn
//! serves them from a tool host wired for the mode the turn runs in
//! ([`ServedTools::turn`]), and rewired when the agent leaves plan mode
//! mid-turn ([`TurnTools::leave_plan`]).
//!
//! The agent has one tool per job. It is declared rho's `questionnaire`,
//! `process`, `agent` and `agents`, `sessions` without recall (it compacts
//! its own context), `skill`, and `ui` where the session's clients draw A2UI
//! surfaces, beside `codemode` and `tool_search`, through which it finds and
//! calls the rest, as a Rho session's model does ([`AppToolSet::declared`]):
//! `workflow`, `rho`, the browser tools, the pull request links and
//! `get_search_content`. It keeps its own files, shell, web search, page
//! reader and checklist: rho's file and shell tools and `fetch_content` are
//! for its scripts alone (`agent::scripts_only`), the former only in a mode
//! that lets it run commands, and `todo` stays out. agy, which has no page
//! reader or checklist, is declared rho's `fetch_content` and `todo`, whose
//! checklist shows as the session's plan. A script's calls run on the
//! session's tool host too, so they ask and are refused as the agent's own
//! calls of the same tools. The user's MCP servers and OpenAPI sources are
//! for its scripts too, whatever its definition's tools and in every mode,
//! as in a Rho session: they load once the session opened, and its turns
//! wait for them ([`ServedTools::sources_loaded`]). What needs rho's own
//! loop (plan exit, MCP reloads) stays out. What needs the daemon
//! to wake the idle session (`watch_pull_request`) is served only where its
//! client takes the turns the daemon starts (`idle_wake: turn`), as for a
//! Rho session: there the session also hears of the turns its `sessions`
//! calls start in other sessions (see `peer_wake`), and every description
//! that tells how results reach the agent promises the wake
//! ([`IdleDelivery`]).
//!
//! No tool grants the agent more than its definition does: what reaches
//! beyond the session is served only to a definition that gives the agent
//! the same reach ([`Reach`], `agent/served.rs`). What runs any command or starts
//! agents or sessions that do (`process`, `agent`, `agents`, `sessions`,
//! `workflow`, the browser, rho's files and shell) needs commands: Claude's
//! `Bash`, listed bare, or agy's `run_command`; `get_search_content`, which
//! reads what the web gave, needs web reads: Claude's `WebFetch` or agy's
//! `search_web`;
//! `fetch_content`, which also reads GitHub signed in with the session's
//! token and clones with `git`, needs both.
//!
//! An agent of rho's that runs on Claude Code (`agent::on_runtime`) is served
//! only what its definition lists besides, and its instructions say which
//! tool stands in for each of rho's names.
//!
//! Each call draws the card a Rho session draws for its call of the same
//! tool, in place of the agent's own (see `served_tools/cards.rs`). The
//! session's A2UI surfaces are the served tools': a client's action on
//! one reaches the `ui` call waiting on it, and one no call waits on waits
//! for a turn to deliver it, as the results of the work the tools start do
//! (see [`delivery`]). The requests the session's subagents make
//! are the session's input requests (see `child_inputs.rs`).
//!
//! A session that reports to the session that started it (see
//! `app::starter_report`) is served `report_to_starter` besides, whatever
//! its definition lists, and its `questionnaire` passes the form up and
//! returns at once (see `self_questions.rs`), as on rho's loop.

use std::{
    collections::HashMap,
    ffi::OsString,
    future::Future,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

use rho_protocol::ToolContent;
use rho_sdk::{
    hooks::HookDispatcher,
    tool::{Tool, ToolInvocationSource},
    ApprovalRequestReceiver, ApprovalSession, CapabilityKind, PolicyDecision, SessionId, ToolHost,
    Workspace,
};
use tokio::sync::{mpsc, watch};

use crate::{
    added_dirs::AddedDirs,
    agent::{
        antigravity_reach, claude_reach, scripts_only, served_within, AgentCapabilities,
        ClaudeNames, Reach, RhoTools, ToolCapability,
    },
    app::{
        agent_binding::{remove_tools_beyond, BoundAgent, BoundRuntime},
        background_delivery::HeldNotices,
        lost_work::LostInbox,
        peer_sessions::PeerInbox,
        policy::AppPolicy,
        session_assembly::{ApprovalInputs, SessionApproval},
        session_events::{runtime_model, LinkSources},
        session_mcp::SessionMcp,
        session_runtime::{ApprovalPolicy, ModeMove, QuestionSupport, SameMode, SessionPermission},
        session_workflows::tool_service::workflow_tool_service,
        starter_report::StarterReport,
        subagent_host_input::{SubagentHostInputBridge, SubagentHostInputRequest},
        subagent_messaging::NoticePoster,
        subagent_pool::SubagentPool,
        tool_sources::{DeferredToolSources, ToolSourceScope},
        triggers::TriggerInbox,
    },
    browser::SessionBrowser,
    config::Config,
    diagnostics::RuntimeDiagnostics,
    hooks::{BlockingHookMissing, HookPipeline},
    permission_policy::{tool_workspace, Away},
    prompt::agent_session::{QuestionWait, ServedToolGuide},
    sdk_config::WorkspaceOptions,
    session::{tree::ShownSurface, Session as StoredSession, SessionPersistence},
    session_environment::SessionEnvironment,
    tools::{
        mcp::{McpAuthorizationMode, McpElicitationSupport},
        report_to_starter::report_to_starter_bundle,
        sdk_registry::{
            AppToolSet, DelegationConfig, IdleDelivery, SessionHost, ToolCaller, ToolSetOptions,
        },
        ui::SurfaceHost,
        workflow_tracker::WorkflowRunTracker,
    },
};
use rho_other_agents::{
    acp_runtime::agent_tools::{AgentTools, McpToolNaming},
    agent_runtime::AgentRuntime,
    cli_runtime::PromptKind,
    permission::PermissionMode,
    run_artifacts::AttachmentEvent,
};
use rho_pull_requests::PullRequestInbox;

pub mod activity;
mod calls;
mod cards;
pub mod delivery;

use activity::AgentActivity;
pub use calls::{AgentWaits, ServedApproval, ServedAsk, ServedQuestion};
use calls::{ToolsByName, TurnCalls, TurnHost};
use cards::CardScope;
use delivery::{TurnDelivery, TurnMailbox};

/// What the agent on `runtime` of a definition that grants `reach` is
/// served of `available`, the host tools the session's config leaves it, on
/// clients that show `questions` or not: no wider grant than its
/// definition's.
fn served_capabilities(
    runtime: AgentRuntime,
    available: &AgentCapabilities,
    questions: QuestionSupport,
    reach: &[Reach],
) -> AgentCapabilities {
    AgentCapabilities::new(
        served_within(runtime, reach)
            .filter(|capability| available.contains(capability))
            .filter(|capability| match questions {
                QuestionSupport::Available => true,
                // A client that shows no questions gets no tool that asks
                // them.
                QuestionSupport::Unavailable => *capability != ToolCapability::Questionnaire,
            })
            .collect(),
    )
}

/// What a session the daemon runs hears through its tools of what happens
/// outside it.
pub struct SessionInboxes {
    pub pull_requests: PullRequestInbox,
    pub triggers: TriggerInbox,
    /// The session's way to the daemon's browser; `None` in a build without
    /// one.
    pub browser: Option<SessionBrowser>,
    /// The ended work the agent has yet to be told of.
    pub lost_work: LostInbox,
}

/// Whose agent the tools are served to.
pub enum ServedTo<'a> {
    /// A session the daemon runs, saved as `file`.
    Session {
        file: &'a StoredSession,
        /// Builds them, once the tools can be served.
        inboxes: &'a dyn Fn() -> SessionInboxes,
    },
    /// A run the `agent` tool started, which works in `cwd`. It gets what a
    /// Rho one gets: no subagents of its own, surfaces, browser or pull
    /// requests, and `notices` to its parent, when one listens.
    Child {
        cwd: PathBuf,
        notices: Option<Arc<dyn NoticePoster>>,
    },
}

/// What a session's served tools are built from as it opens.
pub struct ToolsSetup {
    pub session_host: SessionHost,
    pub config: Config,
    pub config_path: PathBuf,
    pub environment: SessionEnvironment,
    /// Where the delegated agents take capacity: the session's pool.
    pub subagent_pool: SubagentPool,
    /// The host tools the session's config leaves it.
    pub available: AgentCapabilities,
    /// The directories the session added beside its workspace, which its
    /// tools and the agents they start reach as a Rho session's do.
    pub added_dirs: AddedDirs,
    pub questions: QuestionSupport,
    /// The session's A2UI surfaces, when its clients draw them.
    pub surfaces: Option<SurfaceHost>,
    /// Whether the daemon wakes the idle session for its results (see
    /// the daemon's `acp_background::idle_delivery`).
    pub idle: IdleDelivery,
    /// Where the session reports and asks its own questions, when it
    /// reports to the session that started it.
    pub report: Option<StarterReport>,
    /// The activity the tools count (see [`activity`]), and how a request to
    /// them takes back the slot of a turn that lent it.
    pub waits: AgentWaits,
    /// Who answers the approvals the calls need.
    pub approvals: ApprovalPolicy,
}

impl ToolsSetup {
    /// The tools session `id` serves `agent`; `None` for a runtime that
    /// takes none.
    pub fn serve(
        self,
        id: &SessionId,
        agent: &BoundAgent,
        to: ServedTo<'_>,
    ) -> Result<Option<ServedTools>, BlockingHookMissing> {
        let (reach, client, rho_tools) = match agent.runtime() {
            BoundRuntime::ClaudeCli {
                tools, rho_tools, ..
            } => (claude_reach(tools), McpClient::ClaudeCode, rho_tools),
            // Over the stdio bridge: agy takes no MCP server over its
            // connection.
            BoundRuntime::Antigravity { tools, .. } => (
                antigravity_reach(tools),
                McpClient::Antigravity,
                &RhoTools::Every,
            ),
            // Over the stdio bridge too: Kiro takes only HTTP and SSE
            // servers over its connection. Its definitions list no tools:
            // it has them all, as far as the permission mode lets it, and
            // the mode bounds rho's the same way.
            BoundRuntime::Kiro { .. } => (
                vec![Reach::Commands, Reach::WebReads],
                McpClient::Kiro,
                &RhoTools::Every,
            ),
            // Rho's loop serves its own tools, and Devin's agent works on
            // its own cloud VM, which has no way back to them.
            BoundRuntime::Rho { .. } | BoundRuntime::Devin { .. } => return Ok(None),
        };
        let identity = agent.artifact_identity();
        let runtime = agent.runtime().runtime();
        let Self {
            session_host,
            config,
            config_path,
            environment,
            subagent_pool,
            available,
            added_dirs,
            questions,
            surfaces,
            idle,
            report,
            waits,
            approvals,
        } = self;
        let (file, inboxes, notices, cwd) = match to {
            ServedTo::Session { file, inboxes } => {
                (Some(file), Some(inboxes), None, file.cwd().to_path_buf())
            }
            ServedTo::Child { cwd, notices } => (None, None, notices, cwd),
        };
        let mut available = rho_tools.of(available);
        remove_tools_beyond(agent.role(), &mut available);
        let capabilities = served_capabilities(runtime, &available, questions, &reach);
        let left_out = rho_tools.left_out(&capabilities);
        if !left_out.is_empty() {
            tracing::info!(
                agent = %agent.id(),
                tools = left_out.join(", "),
                "left out tools the agent lists but this session can't have"
            );
        }
        // What the `rho` tool reports the session running on.
        let diagnostics = RuntimeDiagnostics::new(&config, session_host.ledger);
        diagnostics.update_identity(
            &identity.provider,
            runtime_model(identity.model.as_deref()),
            config.reasoning,
        );
        diagnostics.update_agent(&identity.agent_id, &identity.agent_fingerprint);
        // The session's hooks gate and hear the calls, as a Rho session's.
        let hooks = crate::hooks::start_for_cwd(&cwd, environment.clone())?;
        if let Some(hooks) = &hooks {
            diagnostics.attach_hooks(hooks);
        }
        let tracker = WorkflowRunTracker::new();
        let (pull_requests, triggers, browser, lost_work) = match inboxes.map(|open| open()) {
            Some(SessionInboxes {
                pull_requests,
                triggers,
                browser,
                lost_work,
            }) => (
                Some(inbox_for(idle, pull_requests)),
                Some(triggers),
                browser,
                Some(lost_work),
            ),
            None => (None, None, None, None),
        };
        let options = ToolSetOptions::new(capabilities)
            .scripts_only(scripts_only(runtime))
            .caller(ToolCaller::ExternalAgent(idle))
            .environment(environment.clone())
            .surfaces(surfaces)
            .result_limit(client.result_limit())
            .pull_requests(pull_requests)
            .triggers(match idle {
                IdleDelivery::WakeTurn => triggers,
                // Nothing would start a turn for a trigger's run.
                IdleDelivery::NextPrompt | IdleDelivery::HoldRun => None,
            })
            .browser(browser)
            .workflow_tracker(tracker.clone())
            .delegation(DelegationConfig::new(
                cwd.clone(),
                config_path.clone(),
                /*catalog*/ None,
                subagent_pool.clone(),
            ))
            .workflow(workflow_tool_service(
                session_host,
                cwd.clone(),
                Some(config_path.clone()),
                tracker,
                subagent_pool,
                environment.clone(),
            ));
        let mut set = AppToolSet::new(session_host, &config, diagnostics, options);
        if let Some(report) = &report {
            set.add_bundle(report_to_starter_bundle(report.clone()));
            // It asks without waiting: nothing below the top of a tree
            // holds a turn open on a person.
            set.bind_self_questions(report.questions().clone());
        }
        if let Some(notices) = notices {
            set.add_bundle(crate::tools::message_parent_bundle(notices));
        }
        set.bind_storage(file);
        set.bind_session_search(id.as_str());
        // Only a session the daemon wakes hears of the turns it starts in
        // other sessions, as a Rho session (see `peer_wake`).
        let peers = match idle {
            IdleDelivery::WakeTurn => Some(PeerInbox::default()),
            IdleDelivery::NextPrompt | IdleDelivery::HoldRun => None,
        };
        if let Some(inbox) = &peers {
            set.bind_peer_sessions(inbox.clone());
        }
        if let Some(manager) = set.subagents() {
            manager.bind_parent_session(id.to_string(), file, SessionPersistence::Saved);
            manager.update_added_dirs(added_dirs.clone());
        }
        // Permission prompts work even for a client without question forms.
        let child_inputs = set.subagents().map(|manager| {
            let (sender, receiver) = SubagentHostInputBridge::queue();
            manager.bind_host_input_to(sender, questions, Away::default());
            receiver
        });
        set.workflow_tracker().bind_parent_session(id.to_string());
        let sources = set.load_tool_sources(&ToolSourceScope {
            config: &config,
            config_path: &config_path,
            cwd: &cwd,
            environment: &environment,
            authorization: McpAuthorizationMode::NonInteractive,
            elicitation: match questions {
                QuestionSupport::Available => McpElicitationSupport::Available,
                QuestionSupport::Unavailable => McpElicitationSupport::Unavailable,
            },
        });
        let served = set.declared();
        let listed: Arc<[rmcp::model::Tool]> = served.iter().map(listed).collect();
        // A description past what the agent keeps reaches the model cut;
        // the `agent` tool's lists the user's agents, which can run past it.
        let limit = client.description_limit();
        for tool in listed.iter() {
            let chars = tool
                .description
                .as_deref()
                .map_or(0, |text| text.chars().count());
            if let Some(limit) = limit.filter(|limit| chars > *limit) {
                tracing::warn!(
                    session = %id,
                    tool = %tool.name,
                    chars,
                    limit,
                    "a served tool's description is longer than the agent is known to keep; the rest may be cut"
                );
            }
        }
        let by_name: HashMap<String, Arc<dyn Tool>> = served
            .iter()
            .map(|tool| (tool.spec().name, Arc::clone(tool)))
            .collect();
        let workspace = WorkspaceOptions { root: cwd.clone() }
            .build_workspace(&added_dirs)
            .map_err(|error| format!("could not open the session's workspace: {error}"));
        let cards = CardScope {
            cwd: cwd.clone(),
            links: LinkSources::new(set.processes().cloned(), set.subagents().cloned()),
            plan: Arc::new(Mutex::new(set.plan())),
        };
        Ok(Some(ServedTools {
            cards,
            session_host,
            approvals,
            set,
            sources,
            config_path,
            served,
            listed,
            by_name: Arc::new(by_name),
            session: id.clone(),
            workspace,
            cwd,
            config,
            environment,
            hooks,
            wired: None,
            held: None,
            waits,
            child_inputs,
            idle,
            peers,
            lost_work,
            report,
            client,
            claude_names: rho_tools.claude_names(),
            left_out,
        }))
    }
}

/// The longest MCP tool description Claude Code keeps whole; it cuts the
/// rest. Receipt: the Claude Agent SDK bundled with claude-agent-acp
/// 0.114.0 (`@anthropic-ai/claude-agent-sdk-linux-x64/claude`) caps a
/// description at `Q3r = 4096` characters by default, `Z3r = 16384` for a
/// tool its tool search defers (`Jle(deferred)`), unless
/// `CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH` says otherwise. Whether a tool
/// is deferred is Claude's choice, so every served tool fits the default.
pub const CLAUDE_MCP_DESCRIPTION_LIMIT: usize = 4096;

/// The longest MCP tool description agy is known to keep whole: no cap,
/// as far as measured. Receipt: agy 1.5.21 (ACP server 1.5.21) handed its
/// model a stdio server's 20,000-character description whole, the model
/// quoting the code at its end. A tripwire for a description past what was
/// seen, not a cut agy makes.
const ANTIGRAVITY_MCP_DESCRIPTION_KEPT: usize = 20_000;

/// The longest MCP tool result Claude Code keeps in the conversation: past
/// it, it saves the result to a file and gives the agent the path and a
/// preview. Receipt: Claude Code 2.1.333, bundled with claude-agent-acp
/// 0.114.0, saves an MCP result past `Qy = 50000` characters (the smaller
/// of that and the tool's `maxResultSizeChars`, 100,000), and passes one of
/// up to half of `MAX_MCP_OUTPUT_TOKENS` (25,000 by default) without
/// counting its tokens, at 4 characters each: 50,000 characters too. A flag
/// Anthropic sets remotely (`tengu_velvet_ibis`) can change both. Used as
/// bytes, which no text has fewer of than characters.
const CLAUDE_MCP_RESULT_LIMIT: usize = 50_000;

/// The longest MCP tool result, in bytes, agy keeps in the conversation:
/// past it, it saves the result to a file and gives the agent the path.
/// Receipt: read from agy 1.6.2's binary, not run: `mcpToolCall.callTool`
/// compares the result with `McpToolConfig.max_output_bytes`, `0x2800` in
/// agy's default config. Its 1.4.7 changelog names the same 10 KB.
const ANTIGRAVITY_MCP_RESULT_LIMIT: usize = 10_240;

/// The longest tool result Kiro keeps in the conversation: of a longer one
/// its model reads the first and last 500 characters, and the path of a file
/// with all of it. Receipt: github.com/dwalleck/cyril's wire audits of
/// `kiro-cli` 2.22.0, engine 0.66.0 (`docs/kiro-2.22.0-wire-audit.md`,
/// section 8), recorded with a shell command; the same handler covers
/// `mcp_*` tools (`docs/kiro-2.19.2-wire-audit.md`). Nobody recorded it for
/// an MCP tool, or on 3.13.0. It counts characters; used as bytes, as
/// [`CLAUDE_MCP_RESULT_LIMIT`] is.
const KIRO_MCP_RESULT_LIMIT: usize = 30_000;

/// The MCP client of the agent's runtime, which names the served tools
/// and keeps as much of their descriptions and results as it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum McpClient {
    ClaudeCode,
    Antigravity,
    Kiro,
}

impl McpClient {
    /// How the agent names the served tools.
    fn naming(self) -> McpToolNaming {
        match self {
            Self::ClaudeCode => rho_other_agents::claude_runtime::MCP_TOOL_NAMING,
            Self::Antigravity => rho_other_agents::antigravity_runtime::policy::MCP_TOOL_NAMING,
            Self::Kiro => rho_other_agents::kiro_runtime::policy::MCP_TOOL_NAMING,
        }
    }

    /// The longest description the agent is known to keep whole; `None`
    /// where nobody measured one.
    fn description_limit(self) -> Option<usize> {
        match self {
            Self::ClaudeCode => Some(CLAUDE_MCP_DESCRIPTION_LIMIT),
            Self::Antigravity => Some(ANTIGRAVITY_MCP_DESCRIPTION_KEPT),
            Self::Kiro => None,
        }
    }

    /// The longest tool result, in bytes, the agent keeps whole.
    fn result_limit(self) -> usize {
        match self {
            Self::ClaudeCode => CLAUDE_MCP_RESULT_LIMIT,
            Self::Antigravity => ANTIGRAVITY_MCP_RESULT_LIMIT,
            Self::Kiro => KIRO_MCP_RESULT_LIMIT,
        }
    }
}

/// `tool` as an MCP server lists it.
fn listed(tool: &Arc<dyn Tool>) -> rmcp::model::Tool {
    let spec = tool.spec();
    let schema = match spec.input_schema {
        serde_json::Value::Object(schema) => schema,
        _ => serde_json::Map::new(),
    };
    rmcp::model::Tool::new(spec.name, spec.description, schema)
}

/// What a turn's run takes of the served tools' background work (see
/// [`ServedTools::deliver_into_turn`]): the turn's side of its delivery,
/// and the run's.
pub type TurnBackground = (TurnDelivery, TurnMailbox);

/// The tools a session serves its agent, for as long as it is loaded.
pub struct ServedTools {
    session_host: SessionHost,
    approvals: ApprovalPolicy,
    /// Owns the tools and what they started.
    set: AppToolSet,
    /// The user's MCP servers and OpenAPI sources, until `set` holds them.
    sources: Option<DeferredToolSources>,
    config_path: PathBuf,
    /// Those the agent is declared, which it may call.
    served: Vec<Arc<dyn Tool>>,
    listed: Arc<[rmcp::model::Tool]>,
    by_name: ToolsByName,
    session: SessionId,
    cwd: PathBuf,
    /// What its calls' cards draw with.
    cards: CardScope,
    /// The workspace calls run in, or why the session has none.
    workspace: Result<Workspace, String>,
    /// The session's config, whatever mode it names.
    config: Config,
    environment: SessionEnvironment,
    /// The session's hooks, if it has any.
    hooks: Option<HookPipeline>,
    /// The approvals and grants of the mode the calls last ran in; none
    /// before the first turn.
    wired: Option<Wired>,
    /// The children's notices the last turn left undelivered, for the next
    /// (see [`delivery`]).
    held: Option<HeldNotices>,
    /// The agent's waits on the tools, whose activity counts the calls
    /// running, whatever turn made them, and the agent's requests to them
    /// outstanding, which hold back the background results a turn is sent and
    /// let a budgeted turn lend its slot.
    waits: AgentWaits,
    /// The requests the session's subagents make, until the session takes
    /// them.
    child_inputs: Option<mpsc::Receiver<SubagentHostInputRequest>>,
    /// Whether the daemon wakes the idle session for the tools' results.
    idle: IdleDelivery,
    /// Notices of the turns the session's `sessions` calls start in other
    /// sessions, where the daemon wakes it for them.
    peers: Option<PeerInbox>,
    /// The work an earlier daemon's end took from the session; none for a
    /// delegated run, which ends with its daemon.
    lost_work: Option<LostInbox>,
    /// Where the session reports and asks its own questions, when it
    /// reports to the session that started it.
    report: Option<StarterReport>,
    /// The agent's MCP client.
    client: McpClient,
    /// Claude's tools for those of rho's its instructions name.
    claude_names: Option<ClaudeNames>,
    /// The tools the agent lists that the session can't have.
    left_out: Vec<String>,
}

/// The served tools' wiring for one mode.
struct Wired {
    /// The mode, and the write grants its policy remembers.
    permission: SessionPermission,
    /// Who answers the calls' approvals: none in a mode whose policy
    /// decides alone.
    session: Option<ApprovalSession>,
    /// The approvals a person answers, in a mode that asks them.
    receiver: Option<ApprovalRequestReceiver>,
}

/// `inbox` as the tools of a session woken as `idle` says hold it.
fn inbox_for(idle: IdleDelivery, inbox: PullRequestInbox) -> PullRequestInbox {
    match idle {
        IdleDelivery::WakeTurn => inbox,
        IdleDelivery::NextPrompt | IdleDelivery::HoldRun => inbox.without_wakes(),
    }
}

impl ServedTools {
    /// Resolves once the session's MCP servers and OpenAPI sources finished
    /// loading; `None` once the tools hold them, or with none to load. It
    /// borrows nothing, so it can be waited for without the session.
    pub fn sources_loaded(&self) -> Option<impl Future<Output = ()> + Send + 'static> {
        self.sources.as_ref().map(DeferredToolSources::loaded)
    }

    /// Takes in the sources once they finished loading, and says whether it
    /// did. Scripts reach them from then on, and the next guide names them.
    pub async fn attach_loaded_sources(&mut self) -> bool {
        match self.sources.take_if(|sources| sources.is_loaded()) {
            Some(sources) => {
                self.set.attach_tool_sources(sources).await;
                true
            }
            None => false,
        }
    }

    /// The MCP servers the session serves, as clients list them.
    pub fn mcp(&self) -> SessionMcp {
        SessionMcp::served(&self.set, self.config_path.clone(), self.sources.as_ref())
    }

    /// What the instructions say of the tools, and the skills they list,
    /// found off the async runtime: finding them reads the skill folders.
    pub async fn guide(&self) -> ServedToolGuide {
        let tools: Vec<String> = self.served.iter().map(|tool| tool.spec().name).collect();
        let skills = match tools.iter().any(|name| name == "skill") {
            true => self.skills().await,
            false => Vec::new(),
        };
        ServedToolGuide {
            tools,
            script_only: self.set.script_only_tools(),
            skills,
            questions: match self.report {
                Some(_) => QuestionWait::PassedUp,
                None => QuestionWait::Held,
            },
            idle: self.idle,
            naming: self.client.naming(),
            claude_names: self.claude_names.clone(),
            left_out: self.left_out.clone(),
        }
    }

    /// The skills rho finds for the session.
    async fn skills(&self) -> Vec<crate::skills::Skill> {
        let cwd = self.cwd.clone();
        let trust = self.environment.project_trust();
        tokio::task::spawn_blocking(move || {
            crate::skills::discover_with_home(
                &cwd,
                rho_other_agents::paths::home_dir().as_deref(),
                trust,
            )
        })
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "could not find the session's skills");
            Vec::new()
        })
    }

    /// The tools for one turn in `mode`, whose commands find executables on
    /// `search_path`.
    pub async fn turn(
        &mut self,
        mode: PermissionMode,
        search_path: Option<OsString>,
    ) -> TurnTools<'_> {
        let host = self.host_in(mode, search_path.clone()).await;
        let (hosts, host) = watch::channel(host);
        let (asks, asked) = mpsc::unbounded_channel();
        let calls = TurnCalls::new(
            Arc::clone(&self.listed),
            Arc::clone(&self.by_name),
            self.cards.clone(),
            host,
            asks,
            self.waits.clone(),
        );
        TurnTools {
            tools: self,
            hosts,
            calls: Arc::new(calls),
            asked,
            search_path,
        }
    }

    /// Runs later calls in `mode` under `config`, read as a client sets the
    /// mode: Auto set again rewires, so a classifier model picked since
    /// takes effect, as in a Rho session. A mode that cannot run keeps the
    /// wiring as it was; each turn in it then tells its calls why.
    pub async fn reapply(&mut self, mode: PermissionMode, config: Config) {
        self.config = config;
        if let Err(why) = self.rewire(mode, SameMode::RebuildAuto).await {
            tracing::debug!(session = %self.session, %why, "rho's tools keep their mode");
        }
    }

    /// The host calls in `mode` run on, rewired first if the last wiring
    /// was of another mode.
    async fn host_in(&mut self, mode: PermissionMode, search_path: Option<OsString>) -> TurnHost {
        self.rewire(mode, SameMode::Keep).await?;
        self.host(search_path)
    }

    /// Wires the approvals and policy of `mode`, keeping the last wiring
    /// when it is of the same mode and `same` keeps it: an allow for the
    /// session holds while the mode does. Write grants carry over as a Rho
    /// session's do. Fails, keeping the wiring as it was, for Auto when no
    /// classifier model can run.
    async fn rewire(&mut self, mode: PermissionMode, same: SameMode) -> Result<(), String> {
        let credentials = self.environment.credentials();
        let moved = match &self.wired {
            Some(wired) => wired
                .permission
                .move_to(mode, &self.config, credentials.as_ref(), same),
            None => ModeMove::first(mode, &self.config, credentials.as_ref()).map(Some),
        }
        .map_err(|error| format!("rho's tools cannot run in this mode: {error}"))?;
        let Some(moved) = moved else {
            return Ok(());
        };
        let SessionApproval { session, receiver } = self.approvals.wire(ApprovalInputs {
            config: moved.config.clone(),
            workspace_root: self.cwd.clone(),
            usage_recording: self.session_host.ledger.recording().await,
            session_writes: moved.writes.clone(),
            credentials,
            secrets: self.environment.secrets_view(),
        });
        // Children the session starts from here on run in its mode, as a
        // Rho session's do.
        if let Some(manager) = self.set.subagents() {
            manager.update_permission_mode(mode);
        }
        self.set.offer_files_and_shell(!matches!(
            mode.decision_for(CapabilityKind::Process),
            PolicyDecision::Deny { .. }
        ));
        let permission = match self.wired.take() {
            Some(Wired { mut permission, .. }) => {
                permission.take(moved);
                permission
            }
            None => moved.into_permission(self.cwd.clone()),
        };
        self.wired = Some(Wired {
            permission,
            session,
            receiver,
        });
        Ok(())
    }

    /// A host for calls as wired, whose commands find executables on
    /// `search_path`.
    fn host(&self, search_path: Option<OsString>) -> TurnHost {
        let workspace = self.workspace.clone()?;
        let Some(wired) = &self.wired else {
            return Err("rho's tools have no approvals wired".to_owned());
        };
        let permission = &wired.permission;
        let mut builder = ToolHost::builder()
            .workspace(tool_workspace(permission.mode, workspace))
            .workspace_policy(AppPolicy::for_mode(
                permission.mode,
                permission.writes.clone(),
                search_path,
                /*channel*/ None,
            ))
            .session_id(self.session.clone())
            // The agent's model made the call: a tool holds back what only
            // a person may start, as for a Rho model's call.
            .invocation_source(ToolInvocationSource::Model);
        if let Some(session) = &wired.session {
            builder = builder.approval_session(session.clone());
        }
        if let Some(hooks) = &self.hooks {
            builder = hooks.attach_tool_host(builder);
        }
        for tool in &self.served {
            builder = builder.tool_shared(Arc::clone(tool));
        }
        builder.build().map_err(|error| error.to_string())
    }

    /// What the agent does with the tools.
    pub(crate) fn activity(&self) -> &AgentActivity {
        &self.waits.activity
    }

    /// The tools, and what they started, whose background work
    /// [`delivery`] reads.
    pub fn set(&self) -> &AppToolSet {
        &self.set
    }

    /// Has the tools hold what a journal's `events` showed of them: `todo`
    /// the checklist, so that a later call can change items of it, and `ui`
    /// the surfaces, so that it takes actions on them and updates to them.
    pub fn restore(&self, events: &[AttachmentEvent]) {
        let plan = events.iter().rev().find_map(|event| match event {
            AttachmentEvent::Plan(entries) => Some(entries),
            _ => None,
        });
        // Without `todo`, the plan is the agent's own.
        if let (true, Some(entries)) = (self.by_name.contains_key("todo"), plan) {
            self.cards
                .plan
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .restore(entries.clone());
        }
        let Some(surfaces) = self.set.surfaces() else {
            return;
        };
        for event in events {
            let AttachmentEvent::ToolContent { key, content } = event else {
                continue;
            };
            for content in content {
                if let ToolContent::Surface { surface, messages } = content {
                    surfaces.restore(&ShownSurface {
                        call: key.clone(),
                        surface: surface.clone(),
                        messages: messages.clone(),
                    });
                }
            }
        }
    }

    /// Whether the daemon wakes the idle session for the tools' results.
    pub fn idle(&self) -> IdleDelivery {
        self.idle
    }

    /// The work an earlier daemon's end took from the session.
    pub(crate) fn lost_work(&self) -> Option<&LostInbox> {
        self.lost_work.as_ref()
    }

    /// Where the session hears of the turns its `sessions` calls start in
    /// other sessions, if the daemon wakes it for them.
    pub fn peers(&self) -> Option<&PeerInbox> {
        self.peers.as_ref()
    }

    /// Where the session reports and asks its own questions, when it
    /// reports to the session that started it.
    pub fn report(&self) -> Option<&StarterReport> {
        self.report.as_ref()
    }

    /// Tells the session's hooks what waits on a person outside a call: a
    /// question of the session's own, or of a subagent of its. It tells
    /// nobody in a session without hooks.
    pub fn hook_dispatcher(&self) -> HookDispatcher {
        let mut builder = ToolHost::builder();
        if let Ok(workspace) = &self.workspace {
            builder = builder.workspace(workspace.clone());
        }
        if let Some(hooks) = &self.hooks {
            builder = hooks.attach_tool_host(builder);
        }
        builder
            .build()
            .expect("a host with no tools has no two of one name")
            .hooks()
    }

    /// The children's notices the last turn left undelivered, held for the
    /// next.
    pub(crate) fn held_notices(&self) -> Option<&HeldNotices> {
        self.held.as_ref()
    }

    /// Starts delivering the tools' background results into a turn,
    /// resuming the children's notices the last turn kept; give what the
    /// turn's run left back with [`Self::keep_notices`], or the whole of it
    /// with [`Self::put_back`] when the turn never ran. A turn whose prompt is
    /// a command (`prompt`) carries none of what waits.
    pub fn deliver_into_turn(&mut self, prompt: PromptKind) -> TurnBackground {
        let held = self.held.take();
        let delivery = delivery::bind(self.session.to_string(), self, held);
        let activity = self.waits.activity.clone();
        TurnDelivery::start(delivery, activity, self.report.clone(), prompt)
    }

    /// Keeps the children's notice binding a turn left, for the next.
    pub fn keep_notices(&mut self, held: Option<HeldNotices>) {
        self.held = held;
    }

    /// Puts back the results `background` reserved for a turn that never
    /// ran, keeping the children's notice binding for the next.
    pub fn put_back(&mut self, (delivery, mailbox): TurnBackground) {
        // The run never took its inbox or prompt: nothing was delivered.
        drop(mailbox);
        self.keep_notices(delivery.finish());
    }

    /// The requests the session's subagents make, for the session to take
    /// once: `None` when the session has no subagent manager.
    pub fn take_child_inputs(&mut self) -> Option<mpsc::Receiver<SubagentHostInputRequest>> {
        self.child_inputs.take()
    }

    /// Stops what the tools started (subagents, processes, browser tabs),
    /// then the session's hooks, once they ran what they heard.
    pub async fn shutdown(self) {
        let Self {
            set,
            hooks,
            sources,
            ..
        } = self;
        // Stops servers that still start.
        drop(sources);
        set.shutdown().await;
        if let Some(hooks) = hooks {
            hooks.shutdown(crate::hooks::DRAIN_GRACE).await;
        }
    }
}

/// One turn's side of the session's served tools.
pub struct TurnTools<'a> {
    tools: &'a mut ServedTools,
    /// Swaps the host the turn's calls start on.
    hosts: watch::Sender<TurnHost>,
    calls: Arc<TurnCalls>,
    asked: mpsc::UnboundedReceiver<ServedAsk>,
    search_path: Option<OsString>,
}

impl TurnTools<'_> {
    /// What the turn's run serves its agent.
    pub fn agent_tools(&self) -> Arc<dyn AgentTools> {
        Arc::clone(&self.calls) as Arc<dyn AgentTools>
    }

    /// The person approved the agent's plan into `mode`: the calls the
    /// turn starts from now on run in it, as the rest of the agent's turn
    /// does, and so do the children they start. Called before the agent
    /// hears of the approval, so none of its later calls runs in plan mode;
    /// calls under way keep the mode they started in. Plan mode requests
    /// no approvals (its policy denies what it would ask), so they lose
    /// none with the old wiring; their questions go to the turn as before.
    pub async fn leave_plan(&mut self, mode: PermissionMode) {
        let host = self.tools.host_in(mode, self.search_path.clone()).await;
        // The plan-mode host it replaces is dropped; calls under way hold their own.
        drop(self.hosts.send_replace(host));
    }

    /// The next thing a call asks or tells the turn.
    pub async fn next(&mut self) -> Option<ServedAsk> {
        // The approvals of the mode wired now, in a mode a person answers.
        let approvals = self
            .tools
            .wired
            .as_mut()
            .and_then(|wired| wired.receiver.as_mut());
        let asked = &mut self.asked;
        tokio::select! {
            Some(approval) = async { approvals?.recv().await } => {
                Some(ServedAsk::Approval(approval))
            }
            Some(told) = asked.recv() => Some(told),
            else => None,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
#[path = "served_tools_fixture.rs"]
pub mod fixture;

#[cfg(test)]
#[path = "served_tools_tests.rs"]
mod tests;
