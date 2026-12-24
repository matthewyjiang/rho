//! Composes selected SDK tool bundles and shuts them down through one contract.

use std::{path::PathBuf, sync::Arc};

#[path = "sdk_registry_bundle.rs"]
mod bundle;
#[path = "sdk_registry_inventory.rs"]
mod inventory;
pub(crate) use bundle::{StaticToolBundle, ToolBundle};
use inventory::ToolInventory;

use rho_sdk::tool::Tool;

use crate::{
    agent::{AgentCapabilities, ToolCapability},
    config::Config,
    diagnostics::RuntimeDiagnostics,
};

use super::{
    advisor::AdvisorSessionStore,
    agent::{DelegationBundleOptions, DelegationToolSelection, SubagentManager},
    code_mode::ContextExposure,
};

#[derive(Clone, Debug)]
pub struct DelegationConfig {
    cwd: PathBuf,
    config_path: PathBuf,
    /// Catalog already discovered for `cwd`; the agent tool rediscovers when
    /// absent.
    catalog: Option<Arc<crate::agent::AgentCatalog>>,
    /// Where the delegated agents take capacity, and who else hears of them.
    pool: crate::app::subagent_pool::SubagentPool,
}

impl DelegationConfig {
    pub(crate) fn new(
        cwd: PathBuf,
        config_path: PathBuf,
        catalog: Option<Arc<crate::agent::AgentCatalog>>,
        pool: crate::app::subagent_pool::SubagentPool,
    ) -> Self {
        Self {
            cwd,
            config_path,
            catalog,
            pool,
        }
    }
}

/// Whose loop calls a tool set's tools, which decides the tools that only
/// rho's own loop can use.
///
/// The two gate `watch_pull_request`, whose news only a turn the daemon
/// starts delivers, differently: a Rho loop gets it with the pull request
/// inbox, which its host gives only a session the daemon wakes, so the
/// inbox's presence is the gate; an external agent gets the inbox, for the
/// link tools, either way, so its [`IdleDelivery`] is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ToolCaller {
    /// Rho's own loop: it gets the orchestration tools (`codemode`,
    /// `tool_search`), recall of the tool results its compaction elided,
    /// and `watch_pull_request`, whose news starts the session's turns,
    /// with the pull request inbox.
    #[default]
    RhoLoop,
    /// An agent on another runtime that rho serves the tools to over MCP:
    /// it orchestrates and compacts on its own, so it gets neither the
    /// orchestration tools nor recall. It gets `watch_pull_request` only
    /// where the daemon wakes it ([`IdleDelivery::WakeTurn`]). The results
    /// of the background work its tools start reach it as
    /// [`IdleDelivery::clause`] says.
    ExternalAgent(IdleDelivery),
}

/// How the results of the background work a tool starts reach
/// [`ToolCaller::ExternalAgent`] once its turn ended (see the daemon's
/// `acp_background`): decided as its session opens, from whether its client
/// takes the turns the daemon starts (`idle_wake: turn`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IdleDelivery {
    /// The daemon starts a turn that delivers them, as it does for a Rho
    /// session.
    WakeTurn,
    /// They wait for the session's next prompt: nothing wakes it.
    NextPrompt,
}

impl IdleDelivery {
    /// The clause each description and instruction that tells the agent
    /// how results reach it carries, so they all say it alike.
    pub(crate) fn clause(self) -> &'static str {
        match self {
            Self::WakeTurn => "rho delivers results to you by itself: during your turn if they land while you work, or as a follow-up message if they land as your turn ends. Once you are idle, rho wakes you with a new turn that carries them, so you may end your turn to wait for a result.",
            Self::NextPrompt => "rho delivers results to you by itself: during your turn if they land while you work, or as a follow-up message if they land as your turn ends. rho never wakes you while you are idle; what lands then comes ahead of the user's next message.",
        }
    }

    /// What `process` says of a service's exit: a service's exit wakes no
    /// session, whatever wakes it for a task's.
    pub(crate) fn service_clause(self) -> &'static str {
        match self {
            Self::WakeTurn => "nothing waits on it, and its exit result never wakes you: it comes with a later turn",
            Self::NextPrompt => "nothing waits on it, and its exit result is delivered the same way",
        }
    }
}

#[derive(Clone)]
pub struct ToolSetOptions {
    capabilities: AgentCapabilities,
    advisor: Option<AdvisorSessionStore>,
    delegation: Option<DelegationConfig>,
    workflow: Option<Arc<dyn super::workflow::WorkflowToolService>>,
    workflow_tracker: super::workflow_tracker::WorkflowRunTracker,
    process_keep_warm: super::process::KeepWarmOffer,
    environment: crate::session_environment::SessionEnvironment,
    surfaces: Option<super::ui::SurfaceHost>,
    pull_requests: Option<crate::app::pull_requests::PullRequestInbox>,
    browser: Option<crate::browser::SessionBrowser>,
    caller: ToolCaller,
    result_limit: Option<usize>,
}

impl Default for ToolSetOptions {
    fn default() -> Self {
        Self::new(AgentCapabilities::all_host_tools())
    }
}

impl ToolSetOptions {
    pub fn new(capabilities: AgentCapabilities) -> Self {
        Self {
            capabilities,
            advisor: None,
            delegation: None,
            workflow: None,
            workflow_tracker: super::workflow_tracker::WorkflowRunTracker::new(),
            process_keep_warm: super::process::KeepWarmOffer::Hidden,
            environment: Default::default(),
            surfaces: None,
            pull_requests: None,
            browser: None,
            caller: ToolCaller::RhoLoop,
            result_limit: None,
        }
    }

    /// Whose loop calls the tools: rho's own unless set
    /// ([`ToolCaller::RhoLoop`]).
    pub(crate) fn caller(mut self, caller: ToolCaller) -> Self {
        self.caller = caller;
        self
    }

    /// The longest tool result, in bytes, the caller's runtime keeps whole:
    /// `ui` returns its notation in parts that fit. No limit unless set.
    pub(crate) fn result_limit(mut self, bytes: usize) -> Self {
        self.result_limit = Some(bytes);
        self
    }

    /// Supplies the session's surfaces, which the `ui` tool shows the user.
    /// Without them the capability alone registers no tool: only a host
    /// whose clients draw A2UI surfaces offers it.
    pub(crate) fn surfaces(mut self, surfaces: Option<super::ui::SurfaceHost>) -> Self {
        self.surfaces = surfaces;
        self
    }

    /// Supplies the session's side of the daemon's pull request service,
    /// which the pull request tools use. Without it the capability alone
    /// registers no tool: only a daemon root session offers them.
    pub(crate) fn pull_requests(
        mut self,
        pull_requests: Option<crate::app::pull_requests::PullRequestInbox>,
    ) -> Self {
        self.pull_requests = pull_requests;
        self
    }

    /// Supplies the session's way to the daemon's browser, which the browser
    /// tools drive. Without it the capability alone registers no tool: only
    /// a daemon session offers them. With it, the tool set keeps the
    /// session's tabs for a person to drive, even when the capability is
    /// absent.
    pub(crate) fn browser(mut self, browser: Option<crate::browser::SessionBrowser>) -> Self {
        self.browser = browser;
        self
    }

    /// The environment the session's children see: process tools, the
    /// advisor, workflow runs, and delegated Rho agents share it.
    pub(crate) fn environment(
        mut self,
        environment: crate::session_environment::SessionEnvironment,
    ) -> Self {
        self.environment = environment;
        self
    }

    /// Advertises `keep_warm` on `process start`. Only a host that runs a
    /// cache warmer (the daemon) may offer it.
    pub(crate) fn process_keep_warm(mut self, offer: super::process::KeepWarmOffer) -> Self {
        self.process_keep_warm = offer;
        self
    }

    /// Supplies the session store the `advisor` tool reads. Without it the
    /// capability alone registers no tool, so runs with no live session to
    /// review cannot offer the advisor.
    ///
    /// The store is kept whether or not advisor mode is on, so a later
    /// `/advisor on` registers the tool without rebuilding the tool set.
    pub fn advisor(mut self, store: AdvisorSessionStore) -> Self {
        self.advisor = Some(store);
        self
    }

    pub fn delegation(mut self, config: DelegationConfig) -> Self {
        self.delegation = Some(config);
        self
    }

    pub(crate) fn workflow(
        mut self,
        service: Arc<dyn super::workflow::WorkflowToolService>,
    ) -> Self {
        self.workflow = Some(service);
        self
    }

    pub(crate) fn workflow_tracker(
        mut self,
        tracker: super::workflow_tracker::WorkflowRunTracker,
    ) -> Self {
        self.workflow_tracker = tracker;
        self
    }
}

/// The `advisor` tool and the store it reads, held whether or not the tool is
/// currently advertised.
///
/// Advisor mode toggles mid-session, and the executor must never see a tool the
/// run does not have, so registration is a state transition on the built tool
/// set rather than a reason to rebuild it.
struct AdvisorTools {
    store: AdvisorSessionStore,
    registration: HostToolRegistration,
}

struct PlanExitTools {
    slot: super::plan_exit::PlanExitSlot,
    registration: HostToolRegistration,
    /// Approvals the tool asks a permission-prompt host, between the host's
    /// prompts. A running prompt takes it to answer them.
    permission_requests: Option<super::plan_exit::PlanPermissionReceiver>,
}

/// Retains ownership independently of whether a host-controlled tool is advertised.
struct HostToolRegistration {
    tool: Arc<dyn Tool>,
    registered: bool,
}

impl HostToolRegistration {
    fn new(tool: Arc<dyn Tool>) -> Self {
        Self {
            tool,
            registered: false,
        }
    }

    fn set_registered(&mut self, tools: &mut Vec<Arc<dyn Tool>>, registered: bool) -> bool {
        if self.registered == registered {
            return false;
        }
        self.registered = registered;
        if registered {
            tools.push(self.tool.clone());
        } else {
            tools.retain(|tool| !Arc::ptr_eq(tool, &self.tool));
        }
        true
    }
}

pub struct AppToolSet {
    inventory: ToolInventory,
    bundles: Vec<Box<dyn ToolBundle>>,
    advisor: Option<AdvisorTools>,
    plan_exit: Option<PlanExitTools>,
    subagents: Option<SubagentManager>,
    /// The agent catalog the `agent` tool spec advertises, when registered.
    advertised_agents: Option<crate::agent::AdvertisedAgents>,
    processes: Option<super::process::ProcessManager>,
    workflow_tracker: super::workflow_tracker::WorkflowRunTracker,
    checkpoint_tracker: Arc<crate::session::workspace_checkpoint::WorkspaceCheckpointTracker>,
    web_access: super::web::WebAccessStore,
    web_search_capable: bool,
    mcp_report: super::mcp::McpSessionReport,
    mcp_catalog: super::mcp::McpCatalog,
    /// The connected MCP servers, apart from `bundles`, shared with the
    /// `mcp_reload` tool so a reload can reconcile them during a turn.
    mcp: super::mcp::McpHost,
    /// Where `request_secret` sends its asks, for the host to answer.
    secret_asks: super::request_secret::SecretAskChannel,
    openapi_report: super::openapi::report::OpenApiReport,
    session_search: super::sessions::SessionBinding,
    /// Where `questionnaire` asks without waiting, once the host binds the
    /// session's own questions (see [`Self::bind_self_questions`]).
    self_asks: super::questionnaire_tool::SelfAsks,
    /// Present only when the `sessions` tool is installed, since recall is
    /// the only way to read an elided result back.
    recall: Option<crate::session::recall::RecallStore>,
    /// What the agent saw of each file, which its `write` checks.
    seen_files: rho_tools::SeenFiles,
    todo: super::todo::TodoState,
    /// The session's A2UI surfaces, when the `ui` tool is installed.
    surfaces: Option<super::ui::SurfaceHost>,
    /// The session's side of the daemon's pull request service, when the
    /// pull request tools are installed.
    pull_requests: Option<crate::app::pull_requests::PullRequestInbox>,
    /// The credentials of the session the tools belong to.
    credentials: Arc<dyn rho_providers::credentials::CredentialStore>,
    /// What the tools see of the session's secrets, which the runtime and
    /// processes mask in tool text.
    secrets: crate::session_environment::SecretsView,
}

impl AppToolSet {
    /// No tools, for a session that reads this process's own credentials,
    /// or rows no tool of rho's ran.
    pub(crate) fn disabled() -> Self {
        Self::disabled_for(Arc::new(crate::credential_store::AppCredentialStore))
    }

    /// No tools, for a session whose credentials are `credentials`.
    pub(crate) fn disabled_for(
        credentials: Arc<dyn rho_providers::credentials::CredentialStore>,
    ) -> Self {
        Self {
            inventory: ToolInventory::default(),
            bundles: Vec::new(),
            advisor: None,
            subagents: None,
            advertised_agents: None,
            plan_exit: None,
            processes: None,
            workflow_tracker: super::workflow_tracker::WorkflowRunTracker::new(),
            checkpoint_tracker: Arc::new(
                crate::session::workspace_checkpoint::WorkspaceCheckpointTracker::new(false),
            ),
            web_access: super::web::WebAccessStore::new(),
            web_search_capable: false,
            mcp_report: super::mcp::McpSessionReport::default(),
            mcp_catalog: super::mcp::McpCatalog::default(),
            mcp: super::mcp::McpHost::default(),
            secret_asks: Default::default(),
            openapi_report: super::openapi::report::OpenApiReport::default(),
            session_search: super::sessions::SessionBinding::default(),
            self_asks: super::questionnaire_tool::SelfAsks::default(),
            recall: None,
            seen_files: rho_tools::SeenFiles::default(),
            todo: super::todo::TodoState::default(),
            surfaces: None,
            pull_requests: None,
            credentials,
            secrets: Default::default(),
        }
    }

    pub fn new(config: &Config, diagnostics: RuntimeDiagnostics, options: ToolSetOptions) -> Self {
        let ToolSetOptions {
            capabilities,
            advisor,
            delegation,
            workflow,
            workflow_tracker,
            process_keep_warm,
            environment,
            surfaces,
            pull_requests,
            browser,
            caller,
            result_limit,
        } = options;
        let mut tool_set = Self::disabled_for(environment.credentials());
        tool_set.secrets = environment.secrets_view();
        tool_set.workflow_tracker = workflow_tracker;
        tool_set.checkpoint_tracker = Arc::new(
            crate::session::workspace_checkpoint::WorkspaceCheckpointTracker::new(
                config.workspace_rewind,
            ),
        );
        // One child-process environment for every process tool, which
        // delegated agents share through `environment`.
        let process_environment = environment.process();

        tool_set.add_bundle(super::coding::sdk_bundle(
            &capabilities,
            config.max_output_bytes,
            process_environment.clone(),
            tool_set.checkpoint_tracker.clone(),
            config.resolved_edit_tool(),
            config.rtk,
            tool_set.seen_files.clone(),
        ));
        if capabilities.contains(&ToolCapability::Process) {
            let bundle = super::process::sdk_bundle(
                config.max_output_bytes,
                process_environment.clone(),
                tool_set.checkpoint_tracker.clone(),
                process_keep_warm,
                caller,
                Arc::new(tool_set.secrets.filter()),
            );
            tool_set.processes = Some(bundle.manager_handle());
            tool_set.add_bundle(bundle);
        }
        if capabilities.contains(&ToolCapability::Skill) {
            tool_set.add_bundle(super::sdk_features::skill_bundle(
                config.max_output_bytes,
                environment.project_trust(),
            ));
        }
        if capabilities.contains(&ToolCapability::Sessions) {
            let recall = match caller {
                ToolCaller::RhoLoop => {
                    let store = crate::session::recall::RecallStore::default();
                    tool_set.recall = Some(store.clone());
                    Some(store)
                }
                ToolCaller::ExternalAgent(_) => None,
            };
            tool_set.add_bundle(super::sessions::sdk_bundle(
                tool_set.session_search.clone(),
                recall,
                config.max_output_bytes,
                environment.clone(),
                config.agent_concurrency,
                config.max_session_depth,
            ));
        }
        if capabilities.contains(&ToolCapability::Rho) {
            tool_set.add_bundle(super::rho::sdk_bundle(
                diagnostics,
                config.max_output_bytes,
                environment.project_trust(),
            ));
        }
        if capabilities.contains(&ToolCapability::Todo) {
            tool_set.add_bundle(super::todo::sdk_bundle(tool_set.todo.clone()));
        }
        if capabilities.contains(&ToolCapability::Questionnaire) {
            tool_set.add_bundle(super::questionnaire_tool::questionnaire_bundle(
                config.questionnaire.expiry,
                tool_set.self_asks.clone(),
            ));
        }
        if let (true, Some(surfaces)) = (capabilities.contains(&ToolCapability::Ui), surfaces) {
            tool_set.add_bundle(super::ui::UiBundle::new(
                surfaces.clone(),
                caller,
                result_limit,
            ));
            tool_set.surfaces = Some(surfaces);
        }
        if let (true, Some(inbox)) = (
            capabilities.contains(&ToolCapability::PullRequests),
            pull_requests,
        ) {
            // A watch's news needs a turn the daemon starts to deliver it.
            match caller {
                ToolCaller::RhoLoop | ToolCaller::ExternalAgent(IdleDelivery::WakeTurn) => {
                    tool_set.add_bundle(super::pull_request::watch_bundle(&inbox));
                }
                ToolCaller::ExternalAgent(IdleDelivery::NextPrompt) => {}
            }
            tool_set.add_bundle(super::pull_request::link_bundle(&inbox));
            tool_set.pull_requests = Some(inbox);
        }
        if let Some(browser) = browser {
            // A person drives the session's tabs from a client whether or
            // not its agent has the browser tools.
            #[cfg(feature = "browser")]
            {
                let tabs = super::browser::session_tabs(browser);
                if capabilities.contains(&ToolCapability::Browser) {
                    tool_set
                        .add_bundle(tabs.agent_bundle(config.max_output_bytes, &config.browser));
                }
                tool_set.add_bundle(tabs);
            }
            #[cfg(not(feature = "browser"))]
            match browser {}
        }
        if let (true, Some(store)) = (capabilities.contains(&ToolCapability::Advisor), advisor) {
            // The tool set owns advisor initialization: the model, the
            // providers it is looked up on and the registration state all
            // come from the same config read.
            store.set_model(super::advisor::advisor_model(config).cloned());
            store.set_providers(config.providers.clone());
            tool_set.advisor = Some(AdvisorTools {
                registration: HostToolRegistration::new(super::advisor::advisor_tool(
                    store.clone(),
                    environment.clone(),
                )),
                store,
            });
            tool_set.set_advisor_registered(super::advisor::advisor_available(config));
        }
        if let (true, Some(service)) = (capabilities.contains(&ToolCapability::Workflow), workflow)
        {
            tool_set.add_bundle(super::workflow::sdk_bundle(
                service,
                config.max_output_bytes,
                caller,
            ));
        }
        #[cfg(debug_assertions)]
        if capabilities.contains(&ToolCapability::Extension(super::tui_fixture::NAME.into())) {
            if let Some(bundle) = super::tui_fixture::sdk_bundle(tool_set.processes.clone()) {
                tool_set.add_bundle(bundle);
            }
        }
        tool_set.web_search_capable = capabilities.contains(&ToolCapability::WebSearch);
        let web_access = tool_set.web_access.clone();
        tool_set.add_bundle(super::web::sdk_bundle(
            config,
            &capabilities,
            process_environment,
            web_access,
            tool_set.credentials(),
        ));

        let delegation_tools = DelegationToolSelection::from_capabilities(&capabilities);
        if let (Some(selection), Some(delegation)) = (delegation_tools, delegation) {
            let mut bundle = super::agent::sdk_bundle(
                config,
                DelegationBundleOptions {
                    cwd: delegation.cwd,
                    tools: selection,
                    config_path: delegation.config_path,
                    catalog: delegation.catalog,
                    environment: environment.clone(),
                    pool: delegation.pool,
                    caller,
                },
                tool_set.checkpoint_tracker.clone(),
            );
            tool_set.subagents = Some(bundle.manager_handle());
            tool_set.advertised_agents = bundle.take_advertised_agents();
            tool_set.add_bundle(bundle);
        }

        tool_set.code_mode().set_mode(config.codemode.mode);
        match caller {
            ToolCaller::RhoLoop => {
                let orchestration = tool_set.code_mode().orchestration_tools();
                tool_set
                    .inventory
                    .extend(&orchestration, ContextExposure::Direct);
            }
            ToolCaller::ExternalAgent(_) => {}
        }

        tool_set
    }

    /// Keeps the session's tabs for a person to drive from a client, as a
    /// tool set without tools does, such as a `--no-tools` launch's, when
    /// the session has a `browser`.
    pub(crate) fn with_person_browser(
        self,
        browser: Option<crate::browser::SessionBrowser>,
    ) -> Self {
        let Some(browser) = browser else {
            return self;
        };
        #[cfg(feature = "browser")]
        {
            let mut tool_set = self;
            tool_set.add_bundle(super::browser::session_tabs(browser));
            tool_set
        }
        #[cfg(not(feature = "browser"))]
        match browser {}
    }

    /// Attach MCP inventory and any live tool bundle from session assembly.
    pub(crate) fn with_mcp(mut self, outcome: super::mcp::McpConnectOutcome) -> Self {
        self.attach_mcp(outcome);
        self
    }

    /// Attach a finished MCP connect onto an already-built tool set.
    pub(crate) fn attach_mcp(&mut self, outcome: super::mcp::McpConnectOutcome) {
        self.mcp_report = outcome.report;
        self.mcp_catalog = outcome.catalog;
        self.mcp.attach(outcome.bundle, self.mcp_catalog.clone());
        // Servers can export hundreds of tools, so none cost context: the
        // model calls them through `codemode`.
        self.inventory
            .extend(&self.mcp.tools(), ContextExposure::Hidden);
    }

    /// Lets the session's MCP servers reload, connecting them with
    /// `options`, those the session connected its servers with at start,
    /// once the session says how it finds them in config
    /// ([`super::mcp::McpHost::set_discovery`]). Registers the `mcp_reload`
    /// tool, which reloads them and, for a server that waits for a secret,
    /// says how to get it, by `request_secret` when `secret_asks` gives the
    /// session that tool.
    pub(crate) fn allow_mcp_reload(
        &mut self,
        options: super::mcp::McpSessionOptions,
        secret_asks: super::request_secret::SessionSecretAsks,
    ) {
        self.mcp.allow_reload(options);
        self.add_bundle(super::mcp::McpReloadBundle::new(
            self.mcp.clone(),
            secret_asks,
        ));
    }

    /// Registers `request_secret` when the host shows a person a secret ask
    /// and gives what they type to the session's commands.
    pub(crate) fn allow_session_secrets(&mut self, asks: super::request_secret::SessionSecretAsks) {
        match asks {
            super::request_secret::SessionSecretAsks::Available => {
                let sender = self.secret_asks.sender();
                self.add_bundle(super::request_secret::bundle(sender, self.secrets.clone()));
            }
            super::request_secret::SessionSecretAsks::Unavailable => {}
        }
    }

    /// Takes the secret asks the host answers, for one prompt;
    /// [`Self::restore_secret_requests`] hands them back.
    pub(crate) fn take_secret_requests(
        &mut self,
    ) -> Option<super::request_secret::SecretRequestReceiver> {
        self.secret_asks.take()
    }

    pub(crate) fn restore_secret_requests(
        &mut self,
        requests: Option<super::request_secret::SecretRequestReceiver>,
    ) {
        self.secret_asks.restore(requests);
    }

    /// The session's MCP servers, which a reload reconciles.
    pub(crate) fn mcp_host(&self) -> &super::mcp::McpHost {
        &self.mcp
    }

    /// Takes in what MCP reloads changed since the last call: the tools of
    /// servers that closed leave the inventory and those of servers that
    /// started join it. Whether any reload changed them, so the runtime must
    /// be rebuilt on the new list.
    pub(crate) fn take_mcp_changes(&mut self) -> bool {
        let Some(super::mcp::McpChanges {
            report,
            retired,
            added,
        }) = self.mcp.take_changes()
        else {
            return false;
        };
        self.inventory.remove(&retired);
        self.inventory.extend(&added, ContextExposure::Hidden);
        self.mcp_report = report;
        true
    }

    /// Attach loaded OpenAPI sources onto an already-built tool set.
    pub(crate) fn attach_openapi(&mut self, outcome: super::openapi::bundle::OpenApiLoadOutcome) {
        self.openapi_report = outcome.report;
        if let Some(bundle) = outcome.bundle {
            self.add_bundle(bundle);
        }
    }

    /// Registers a bundle so nested calls and discovery see its tools immediately.
    pub(crate) fn add_bundle(&mut self, bundle: impl ToolBundle + 'static) {
        self.inventory
            .extend(bundle.tools(), bundle.context_exposure());
        self.bundles.push(Box::new(bundle));
    }

    pub(crate) fn bind_session_search(&self, id: &str) {
        self.session_search.bind(id);
    }

    /// Has `questionnaire` ask through `questions` and return at once, for
    /// a session that reports to its starter (see `app::self_questions`).
    pub(crate) fn bind_self_questions(&self, questions: crate::app::self_questions::SelfQuestions) {
        self.self_asks.bind(questions);
    }

    /// Gives the `sessions` tool the inbox where the daemon tells this
    /// session of the turns it starts (see `app::peer_sessions`).
    pub(crate) fn bind_peer_sessions(&self, inbox: crate::app::peer_sessions::PeerInbox) {
        self.session_search.bind_peers(inbox);
    }

    /// Binds what the tools keep beside the session's transcript: the tool
    /// results compaction elides, when recall is available, and what the
    /// agent saw of each file.
    pub(crate) fn bind_storage(&self, storage: Option<&crate::session::Session>) {
        self.storage_binding()(storage);
    }

    pub(crate) fn storage_binding(
        &self,
    ) -> impl Fn(Option<&crate::session::Session>) + Send + Sync + 'static {
        let (recall, seen) = (self.recall.clone(), self.seen_files.clone());
        move |storage| {
            if let Some(recall) = &recall {
                recall.bind(storage.and_then(crate::session::Session::recall_dir));
            }
            if let Some(session) = storage {
                crate::session::seen_files::keep(&seen, session);
            }
        }
    }

    /// Gives a fork what `parent`'s agent saw of files.
    pub(crate) fn inherit_seen_files(&self, parent: &crate::session::Session) {
        crate::session::seen_files::inherit(&self.seen_files, parent);
    }

    /// Recall store for the compactor and session sidecars, or `None` when
    /// this agent cannot call `sessions` and so could never recall.
    pub(crate) fn recall_store(&self) -> Option<crate::session::recall::RecallStore> {
        self.recall.clone()
    }

    /// The session's A2UI surfaces, when it offers the `ui` tool.
    pub(crate) fn surfaces(&self) -> Option<&super::ui::SurfaceHost> {
        self.surfaces.as_ref()
    }

    /// The session's side of the daemon's pull request service, when it
    /// offers the pull request tools.
    pub(crate) fn pull_requests(&self) -> Option<&crate::app::pull_requests::PullRequestInbox> {
        self.pull_requests.as_ref()
    }

    /// The built-in tools the session reaches only through `codemode`, for
    /// its system prompt.
    pub(crate) fn script_only_tools(&self) -> crate::prompt::ScriptOnlyTools {
        crate::prompt::ScriptOnlyTools {
            summaries: self
                .bundles
                .iter()
                .filter_map(|bundle| bundle.script_only_summary())
                .map(str::to_owned)
                .collect(),
        }
    }

    pub(crate) fn todo_state(&self) -> super::todo::TodoState {
        self.todo.clone()
    }

    /// The credentials of the session the tools belong to, which the models
    /// that run beside it, such as a compaction summarizer, sign in with.
    pub(crate) fn credentials(&self) -> Arc<dyn rho_providers::credentials::CredentialStore> {
        Arc::clone(&self.credentials)
    }

    /// Prompts and resources connected servers offer the user.
    pub(crate) fn mcp_catalog(&self) -> &super::mcp::McpCatalog {
        &self.mcp_catalog
    }

    pub(crate) fn mcp_report(&self) -> &super::mcp::McpSessionReport {
        &self.mcp_report
    }

    pub(crate) fn openapi_report(&self) -> &super::openapi::report::OpenApiReport {
        &self.openapi_report
    }

    /// Full executable tool list for a runtime build.
    pub fn tools(&self) -> &[Arc<dyn Tool>] {
        self.inventory.tools()
    }

    pub(crate) fn code_mode(&self) -> &Arc<super::code_mode::CodeModeSurface> {
        self.inventory.surface()
    }

    /// Live per-request model advertisement, installed by the runtime builder.
    pub fn tool_visibility(&self) -> Arc<dyn rho_sdk::tool::ToolVisibility> {
        self.code_mode().clone()
    }

    /// What every tool call's text passes through, installed by the runtime
    /// builder: it masks the secrets given to the session, whose
    /// environment delegated agents share, so theirs is masked too.
    pub(crate) fn tool_text_filter(&self) -> Arc<dyn rho_sdk::tool::ToolTextFilter> {
        Arc::new(self.secrets.filter())
    }

    pub fn specs(&self) -> Vec<rho_sdk::model::ToolSpec> {
        let specs = self
            .tools()
            .iter()
            .map(|tool| tool.spec())
            .collect::<Vec<_>>();
        rho_sdk::tool::advertised_specs(&specs, self.tool_visibility().as_ref())
    }

    /// Returns registry names without applying any additional capability filter.
    pub fn unfiltered_names(&self) -> impl Iterator<Item = String> + '_ {
        self.inventory
            .named_tools()
            .map(|(name, _)| name.to_owned())
    }

    pub fn contains(&self, name: &str) -> bool {
        self.inventory
            .named_tools()
            .any(|(registered, _)| registered == name)
    }

    /// Gets an executable handle without applying model advertisement filters.
    pub(crate) fn tool_named(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.inventory
            .named_tools()
            .find(|(registered, _)| *registered == name)
            .map(|(_, tool)| tool.clone())
    }

    /// Replaces the native `agent` and `agents` tools the session has with
    /// `agent` and `agents`, adding neither one it lacks. The native bundle
    /// stays alive (with an idle manager) for lifecycle and permission
    /// updates; replacement tools own their own execution state.
    pub(crate) fn replace_delegation_tools(&mut self, agent: Arc<dyn Tool>, agents: Arc<dyn Tool>) {
        self.inventory.mutate(|tools| {
            for tool in tools.iter_mut() {
                match tool.spec().name.as_str() {
                    "agent" => *tool = Arc::clone(&agent),
                    "agents" => *tool = Arc::clone(&agents),
                    _ => {}
                }
            }
        });
    }

    /// The advisor's session store, present whenever the run may offer the
    /// advisor, even while advisor mode is off.
    pub fn advisor(&self) -> Option<&AdvisorSessionStore> {
        self.advisor.as_ref().map(|advisor| &advisor.store)
    }

    /// Whether the `advisor` tool is currently advertised to the model.
    pub fn advisor_registered(&self) -> bool {
        self.advisor
            .as_ref()
            .is_some_and(|advisor| advisor.registration.registered)
    }

    /// Adds or removes the `advisor` tool, so `/advisor` reaches the next
    /// runtime build without disturbing tools that hold live state.
    ///
    /// Returns whether the advertised tool list changed; callers rebuild the
    /// runtime only then.
    pub fn set_advisor_registered(&mut self, registered: bool) -> bool {
        let Some(advisor) = self.advisor.as_mut() else {
            return false;
        };
        self.inventory
            .mutate(|tools| advisor.registration.set_registered(tools, registered))
    }

    /// Installs plan handoff for an interactive host that asks the user with
    /// a permission prompt.
    pub(crate) fn with_plan_exit_host(mut self, config: &Config) -> Self {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let slot = super::plan_exit::PlanExitSlot::default();
        self.plan_exit = Some(PlanExitTools {
            registration: HostToolRegistration::new(Arc::new(super::plan_exit::PlanExitTool {
                slot: Some(slot.clone()),
                permission_requests: sender,
                classifier_configured: config
                    .internal_agents
                    .contains_key(crate::agent::PERMISSION_CLASSIFIER_AGENT_ID),
            })),
            slot,
            permission_requests: Some(receiver),
        });
        self.set_plan_exit_registered(config.permission_mode);
        self
    }

    /// Takes the plan approvals a permission-prompt host answers, for one
    /// prompt; [`Self::restore_plan_permission_requests`] hands them back.
    pub(crate) fn take_plan_permission_requests(
        &mut self,
    ) -> Option<super::plan_exit::PlanPermissionReceiver> {
        self.plan_exit.as_mut()?.permission_requests.take()
    }

    pub(crate) fn restore_plan_permission_requests(
        &mut self,
        requests: Option<super::plan_exit::PlanPermissionReceiver>,
    ) {
        if let (Some(plan_exit), Some(requests)) = (self.plan_exit.as_mut(), requests) {
            plan_exit.permission_requests = Some(requests);
        }
    }

    pub(crate) fn set_plan_exit_registered(
        &mut self,
        mode: crate::permission::PermissionMode,
    ) -> bool {
        let Some(plan_exit) = self.plan_exit.as_mut() else {
            return false;
        };
        self.inventory.mutate(|tools| {
            plan_exit
                .registration
                .set_registered(tools, mode == crate::permission::PermissionMode::Plan)
        })
    }

    pub(crate) fn take_plan_exit_decision(&self) -> Option<super::plan_exit::PlanExitDecision> {
        self.plan_exit.as_ref()?.slot.take()
    }

    pub fn subagents(&self) -> Option<&SubagentManager> {
        self.subagents.as_ref()
    }

    pub(crate) fn advertised_agents(&self) -> Option<&crate::agent::AdvertisedAgents> {
        self.advertised_agents.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn set_advertised_agents_for_tests(
        &mut self,
        advertised: crate::agent::AdvertisedAgents,
    ) {
        self.advertised_agents = Some(advertised);
    }

    /// Gives a tool set built without a config a session's pull request
    /// inbox, as a daemon session whose turns the daemon starts has.
    #[cfg(test)]
    pub(crate) fn set_pull_requests_for_tests(
        &mut self,
        inbox: crate::app::pull_requests::PullRequestInbox,
    ) {
        self.pull_requests = Some(inbox);
    }

    pub fn processes(&self) -> Option<&super::process::ProcessManager> {
        self.processes.as_ref()
    }

    pub fn workflow_tracker(&self) -> &super::workflow_tracker::WorkflowRunTracker {
        &self.workflow_tracker
    }

    /// Makes a tool set built without a config take workspace checkpoints.
    #[cfg(test)]
    pub(crate) fn take_checkpoints_for_tests(&mut self) {
        self.checkpoint_tracker = Arc::new(
            crate::session::workspace_checkpoint::WorkspaceCheckpointTracker::new(
                /*enabled*/ true,
            ),
        );
    }

    pub fn checkpoint_tracker(
        &self,
    ) -> &Arc<crate::session::workspace_checkpoint::WorkspaceCheckpointTracker> {
        &self.checkpoint_tracker
    }

    pub async fn shutdown(&self) {
        self.mcp.close().await;
        for bundle in &self.bundles {
            bundle.shutdown().await;
        }
    }
}

#[cfg(test)]
#[path = "sdk_registry_tests.rs"]
mod tests;
