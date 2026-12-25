//! What the rho daemon answers over `rho-protocol`.
//!
//! `crate::daemon` is the generic transport (socket, lock, accept loop) and
//! never learns what a session is; [`DaemonHost`] is the [`Service`] it routes
//! requests to, and `app::daemon_cli` wires the two together. The host owns
//! the job registry (`jobs/`), whose records outlive the daemon, and the
//! sessions it has loaded (`sessions/`), which own the budget their
//! subagents share (`subagents.rs`). It also writes the credential store
//! those sessions read (`auth.rs`), reports and chooses that store
//! (`store.rs`), runs the interactive logins clients start, relaying each
//! to its client (`logins.rs`), fetches the provider model lists its
//! clients pick models from (`models.rs`), lists the providers a setup
//! screen offers to sign in to (`providers.rs`), and lists the MCP servers and
//! hooks its configuration sets up without a session (`configured.rs`). It
//! re-executes the daemon in place on `rho/daemon/restart` and once a
//! replaced executable finds it idle (`upgrade.rs`, #1713), and the daemon
//! it re-executes continues the session turns that restart interrupted
//! (`sessions/restart_resume.rs`). It updates rho on its machine for a
//! person's frontend, then moves onto it (`machine_update.rs`), and installs
//! a runtime's missing program there (`runtime_installs.rs`) and runs its
//! agent's own sign-in for a client (`runtime_logins.rs`). Such an install
//! outlives the connection that asked for it (`installs.rs`).

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use rho_protocol::methods::*;
use rho_protocol::{
    BuildId, ConfigWatch, JobWatch, LoginStream, ModelWatch, ProtocolVersion, RestartCost,
    RpcError, Service, SettingsService, Subscription, PROTOCOL_VERSION,
};
use rho_providers::credentials::CredentialStoreBackend;

use crate::{
    app::{
        daemon_listen::NetworkState,
        mesh::identity::ThisMachine,
        pull_requests::{unix_ms, ForgeRegistry},
    },
    daemon::{user_login::UserLogin, Ending, Shutdown},
};

mod agents;
mod agents_file;
mod auth;
mod bridge_calls;
mod cliproxyapi;
mod compression;
mod configured;
mod devices;
mod ending;
mod features;
mod global_files;
mod hooks_config;
mod hooks_file;
mod hooks_store;
mod installs;
mod job_feed;
mod job_records;
mod jobs;
mod limits;
mod logins;
mod machine;
mod machine_bot;
mod machine_forge;
mod machine_fs;
mod machine_git;
mod machine_shell;
#[cfg(test)]
mod machine_test_support;
mod machine_update;
mod mcp_logins;
mod mcp_probe;
mod mcp_secrets;
mod mcp_status;
mod mesh;
mod models;
mod monitor;
mod outside_wakes;
mod plugins;
mod providers;
mod push;
mod runtime_installs;
mod runtime_logins;
mod runtime_sign_in;
mod runtimes;
mod service;
mod sessions;
mod settings;
mod settings_service;
pub(super) mod shared_setup;
mod skills;
mod store;
mod subagents;
mod sync;
mod text_file;
mod upgrade;
mod wire;
mod work;

use job_feed::JobFeed;
pub(super) use job_records::{JobRecords, Startup};
use jobs::JobRegistry;
use logins::Logins;
use machine_update::Daemon;
use runtime_installs::RuntimeInstalls;
pub(super) use service::HostedService;
use sessions::{Pass, Prune, Sessions};
pub(super) use sessions::{DAEMON_COMMANDS, UNLOAD_IDLE_AFTER};
use upgrade::Upgrades;
use work::Work;

// Allow a local and a paired frontend to read together. Each scan sorts
// independently and consumes a blocking worker even after disconnect.
const HISTORY_READS: usize = 2;

/// The daemon's protocol service.
pub(super) struct DaemonHost {
    shared_setup: Arc<shared_setup::SharedStore>,
    socket: PathBuf,
    started_at: u64,
    started: Instant,
    shutdown: Shutdown,
    jobs: Arc<JobRegistry>,
    /// What a restart would cut short, counted.
    work: Work,
    /// The job list connections follow.
    job_feed: Arc<JobFeed>,
    /// Shared with the logins, which refresh the sessions' options once
    /// they saved a credential.
    sessions: Arc<Sessions>,
    limits: crate::usage_limits::Limits,
    history_reads: Arc<tokio::sync::Semaphore>,
    monitor: monitor::Drafts,
    logins: Arc<Logins>,
    plugins: plugins::Plugins,
    /// The hooks files `rho/hooks/file/*` and `rho/hooks/config/*` write.
    hooks_store: hooks_store::HooksStore,
    /// The user's global instructions and prompt templates.
    global_files: Arc<global_files::GlobalFiles>,
    /// The user's own skills.
    skills: Arc<skills::Skills>,
    /// Shared with the machine's updates, which answer from a replacement
    /// the watch already probed.
    upgrades: Arc<Upgrades>,
    /// Connections whose handshake the daemon accepted and that have not
    /// left: the clients a restart would disconnect.
    clients: AtomicU64,
    /// `RHO_CREDENTIAL_STORE` in the daemon's environment, parsed once at
    /// startup, which refuses a value it does not know.
    store_environment: Option<CredentialStoreBackend>,
    /// The one-time keys `rho/sync/recipient` issued.
    sync: sync::SecretSync,
    /// Answers host calls.
    machine: machine::Machine,
    /// Push: the sessions schedule it, `rho/device/push/reload` and the
    /// start ([`Self::load_push`], in `push.rs`) turn it on and off.
    push: Arc<crate::app::push::Push>,
    /// Which daemon this is, as every hello and status names it.
    this_machine: ThisMachine,
    /// Where it listens on the network itself, if it was set to.
    network: Option<Arc<NetworkState>>,
    /// rho's own service, which a test's host has none of.
    service: Option<Arc<HostedService>>,
    /// The rho a restart runs in place of the one at the daemon's path, once
    /// an update put it elsewhere.
    moved_to: std::sync::Mutex<Option<PathBuf>>,
}

impl DaemonHost {
    /// A host for the daemon of `rho_home` listening on `socket` since
    /// `started_at` (Unix seconds), keeping its jobs in `jobs`, with
    /// `store_environment` its parsed `RHO_CREDENTIAL_STORE`, naming itself
    /// as `this_machine` does.
    /// `rho/daemon/stop` calls [`Self::begin_stop`], `rho/daemon/restart`
    /// [`Self::begin_restart`], and `rho/daemon/replace`
    /// [`Self::begin_replace`], which request `shutdown`, the transport's;
    /// once the transport stopped serving, call [`Self::stop_sessions`].
    pub(super) fn new(
        JobRecords {
            jobs,
            interrupted_by_restart,
        }: JobRecords,
        rho_home: &Path,
        socket: PathBuf,
        started_at: u64,
        shutdown: Shutdown,
        store_environment: Option<CredentialStoreBackend>,
        this_machine: ThisMachine,
    ) -> Self {
        let login = Arc::new(UserLogin::of_this_account());
        let forges = ForgeRegistry::for_daemon(Arc::clone(&login));
        let sessions = Sessions::new(Arc::clone(&jobs), rho_home, forges);
        let shared_setup = Arc::new(shared_setup::SharedStore::new(
            this_machine.state_dir(),
            this_machine.identity().id,
            Arc::clone(sessions.settings()),
        ));
        let uploads = sessions::uploads::Service::start(&sessions);
        machine_fs::lead_folders::serve(rho_home, sessions.made_folders());
        sessions.resume_after_restart(interrupted_by_restart);
        sessions.note_restart_notices();
        let push = Arc::clone(sessions.push());
        let logins = Arc::new(Logins::new(shutdown.clone()));
        let upgrades = Arc::new(Upgrades::default());
        let work = Work {
            jobs: Arc::clone(&jobs),
            logins: Arc::clone(&logins),
            sessions: Arc::clone(&sessions),
            installs: Arc::new(RuntimeInstalls::new(rho_home, &shutdown)),
            guest_installs: Arc::new(sessions.guest_installs(shutdown.token().clone())),
        };
        let daemon = Daemon {
            // What an update that moves once idle waits for.
            in_progress: {
                let work = work.clone();
                Arc::new(move || work.in_progress())
            },
            replaced: {
                let upgrades = Arc::clone(&upgrades);
                Arc::new(move || upgrades.pending())
            },
            shutdown: shutdown.clone(),
        };
        Self {
            socket,
            started_at,
            started: Instant::now(),
            limits: Default::default(),
            history_reads: Arc::new(tokio::sync::Semaphore::new(HISTORY_READS)),
            monitor: Default::default(),
            job_feed: JobFeed::new(Arc::clone(&jobs), Arc::clone(&sessions)),
            machine: machine::Machine::new(rho_home, daemon, uploads, &sessions, login)
                .with_runtime_installs(Arc::clone(&work.installs))
                .with_guest_installs(Arc::clone(&work.guest_installs))
                .with_logins(Arc::clone(&logins))
                .with_push(Arc::clone(&push))
                .with_mesh(
                    this_machine.clone(),
                    Arc::clone(&sessions),
                    Arc::clone(&shared_setup),
                ),
            shared_setup,
            work,
            sessions,
            logins,
            plugins: plugins::Plugins::new(rho_home.to_path_buf()),
            hooks_store: hooks_store::HooksStore::new(rho_home),
            global_files: Arc::new(global_files::GlobalFiles::new(rho_home)),
            skills: Arc::new(skills::Skills::new()),
            upgrades,
            clients: AtomicU64::new(0),
            shutdown,
            jobs,
            store_environment,
            sync: sync::SecretSync::default(),
            push,
            this_machine,
            network: None,
            service: None,
            moved_to: std::sync::Mutex::default(),
        }
    }

    /// The host, whose status says how listening on `network` goes.
    pub(super) fn with_network(mut self, network: Option<Arc<NetworkState>>) -> Self {
        self.network = network;
        self
    }

    /// The host, which answers for `service`.
    pub(super) fn with_service(mut self, service: Arc<HostedService>) -> Self {
        self.machine.set_service(Arc::clone(&service));
        self.service = Some(service);
        self
    }

    /// The rho a restart runs, when it is not the one at the daemon's path.
    pub(super) fn moved_to(&self) -> Option<PathBuf> {
        self.moved_to
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The links to other machines this daemon keeps up: run `keep_up`
    /// beside the daemon, and hand it the bridge's reverse channels.
    pub(super) fn links(&self) -> &crate::app::mesh::supervisor::Links {
        self.machine
            .links()
            .expect("a daemon's machine keeps its links")
    }

    /// Everything a restart would cut short, which an upgrade waits for.
    fn in_progress(&self) -> u64 {
        self.work.in_progress()
    }

    /// What a restart would cost now: what an upgrade waits for, which
    /// `status` reports pending, and the clients it would leave without a
    /// daemon they can use.
    fn restart_cost(&self) -> RestartCost {
        RestartCost {
            in_progress: self.in_progress(),
            clients: self.clients.load(Ordering::Relaxed),
        }
    }

    /// Whether the daemon's stop, or restart, has begun.
    pub(super) fn stopping(&self) -> bool {
        self.shutdown.is_requested()
    }

    /// Unloads each session once it sat idle for `grace`, or discards it
    /// when it saved nothing, and forgets the sessions deleted without the
    /// daemon, until the daemon starts stopping (#1661).
    pub(super) async fn unload_idle_sessions(&self, grace: Duration) {
        tokio::join!(
            self.sessions.unload_idle(grace),
            self.sessions.forget_deleted_sessions(),
        );
    }

    /// Deletes the sync journal if it expired while the daemon was down.
    pub(super) async fn sweep_sync_journal(&self) {
        self.sync.sweep_journal().await;
    }

    /// Removes what guest pack installs a killed daemon ran left.
    pub(super) async fn sweep_guest_installs(&self) {
        self.work.guest_installs.sweep().await;
    }

    /// Finishes or undoes the deletes of worktrees the last daemon left
    /// midway. Run it before serving, so no session opens before.
    pub(super) async fn recover_worktree_deletes(&self) {
        self.sessions.recover_worktree_deletes().await;
    }

    /// Prunes the worktrees soon after the daemon starts and once a day after
    /// that, until the daemon starts stopping.
    pub(super) async fn prune_worktrees_daily(&self) {
        self.sessions.prune_worktrees_daily().await;
    }

    /// Stops the turns under way, waits for them to save, and records them
    /// interrupted; that wait's budget runs from `stop_requested`, or from
    /// this call for a restart. Waits too for the runtime install the stop
    /// cut short to kill its npm, a guest pack's to end, and the sign-ins of
    /// runtimes' agents to end theirs. Call once the transport stopped
    /// serving, before releasing the daemon lock.
    /// Returns whether all of it finished in time: a turn stuck past the
    /// budget still holds processes only exiting ends.
    pub(super) async fn stop_sessions(&self, stop_requested: tokio::time::Instant) -> bool {
        let (drained, (), (), ()) = tokio::join!(
            self.sessions.stop(self.shutdown.ending(), stop_requested),
            self.work.installs.stopped(),
            self.work.guest_installs.stopped(),
            self.logins.agents_stopped()
        );
        drained
    }
}

/// The commands a new daemon session in `cwd`, on the process config
/// `config`, lists as it opens, before its MCP servers connect: with the
/// tools `capabilities` grants its agent, none for an agent on another
/// runtime. Reads the files, so not for a runtime thread.
pub(crate) fn new_session_commands(
    cwd: &Path,
    capabilities: Option<&crate::agent::AgentCapabilities>,
    config: &crate::config::Config,
) -> Vec<rho_protocol::SessionCommand> {
    crate::app::session_options::CommandMenu::new_session(cwd, capabilities, DAEMON_COMMANDS)
        .list(config)
}

impl Service for DaemonHost {
    async fn status(&self) -> DaemonStatus {
        let in_progress = self.jobs.in_progress();
        DaemonStatus {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            protocol: PROTOCOL_VERSION,
            started_at: self.started_at,
            uptime_secs: self.started.elapsed().as_secs(),
            jobs: u64::try_from(in_progress).unwrap_or(u64::MAX),
            in_progress: self.in_progress(),
            socket: self.socket.clone(),
            credential_store: store::status(self.store_environment).await,
            upgrade: self.upgrades.pending().map(|version| PendingUpgrade {
                version,
                waiting_for: self.in_progress(),
            }),
        }
    }

    async fn answer_status(&self) -> DaemonStatusAnswer {
        // The asking connection is one of them.
        let others = self.clients.load(Ordering::Relaxed).saturating_sub(1);
        let mut answer = DaemonStatusAnswer::new(self.status().await, Some(others));
        answer.network = self.network.as_ref().map(|network| network.report());
        if let Some(service) = &self.service {
            answer.service = service.status().await;
        }
        answer
    }

    fn identity(&self) -> Option<DaemonIdentity> {
        Some(self.this_machine.identity())
    }

    fn hello(&self, client: &ClientInfo) {
        self.clients.fetch_add(1, Ordering::Relaxed);
        self.upgrades.heard(client);
    }

    fn left(&self) {
        self.clients.fetch_sub(1, Ordering::Relaxed);
    }

    fn host(&self) -> &impl rho_protocol::HostService {
        &self.machine
    }

    fn left_connection(&self, connection: rho_protocol::ConnectionId) {
        self.left();
        #[cfg(feature = "browser")]
        self.sessions.browser_connection_left(connection);
        self.monitor.discard(connection);
    }

    fn refused_newer(&self, client: ProtocolVersion) -> RestartCost {
        let cost = self.restart_cost();
        // That client stops this daemon when the restart is free, so the
        // log says whether it may.
        tracing::info!(
            %client,
            in_progress = cost.in_progress,
            clients = cost.clients,
            may_replace = cost.is_free(),
            "refused a client of a newer protocol"
        );
        cost
    }

    fn skewed(&self, client: &ClientInfo, build: &BuildId) -> RestartCost {
        let cost = self.restart_cost();
        tracing::info!(
            client = %client.name,
            version = %client.version,
            %build,
            in_progress = cost.in_progress,
            clients = cost.clients,
            "accepted a client of another build"
        );
        cost
    }

    fn compression(&self) -> &impl rho_protocol::CompressionHooks {
        self
    }

    fn session_order(&self) -> &impl rho_protocol::SessionOrder {
        &*self.sessions
    }

    async fn stop(&self) {
        tracing::info!("stop requested");
        self.begin_stop();
    }

    async fn restart(&self) {
        tracing::info!("restart requested");
        self.begin_restart();
    }

    // As a stop, for a client that starts another daemon in this one's
    // place, which every client is told.
    async fn replace(&self, _: ReplaceParams) -> Result<ReplaceResponse, RpcError> {
        tracing::info!("replacement requested");
        self.begin_replace();
        Ok(ReplaceResponse::default())
    }

    async fn new_session_query(
        &self,
        query: rho_protocol::SessionNewQuery,
    ) -> Result<SessionNewResponse, RpcError> {
        self.sessions.open_new(query).await
    }

    async fn list_runtimes(
        &self,
        params: rho_protocol::RuntimeListParams,
    ) -> Result<rho_protocol::RuntimeListResponse, RpcError> {
        runtimes::list(params, self.sessions.settings()).await
    }

    async fn list_providers(
        &self,
        params: ProviderListParams,
    ) -> Result<ProviderListResponse, RpcError> {
        providers::list(params).await
    }

    async fn fork_session(
        &self,
        params: SessionForkParams,
    ) -> Result<SessionForkResponse, RpcError> {
        self.sessions.fork(params).await
    }

    async fn answer_prompt(
        &self,
        params: SessionPromptParams,
    ) -> Result<SessionPromptAnswer, RpcError> {
        self.sessions.prompt(params).await
    }

    async fn answer_prompt_query(
        &self,
        query: rho_protocol::SessionPromptQuery,
    ) -> Result<SessionPromptAnswer, RpcError> {
        self.sessions.prompt(query).await
    }

    fn features(&self) -> BTreeSet<DaemonFeature> {
        self.features_now()
    }

    // Asked once per connection as the transport closes them, by when the
    // ending is decided. A restart re-executes the executable at its path,
    // so one whose replacement the upgrade watch already probed runs that.
    fn ending(&self) -> Option<DaemonEnding> {
        Some(match self.shutdown.ending() {
            Ending::Stop => DaemonEnding::Stop,
            Ending::Replace => DaemonEnding::Replace,
            Ending::Restart => match self.upgrades.pending() {
                Some(version) => DaemonEnding::upgrade(version),
                None => DaemonEnding::Restart,
            },
        })
    }

    async fn prompt_sent(
        &self,
        params: SessionPromptSentParams,
    ) -> Result<SessionPromptSentResponse, RpcError> {
        self.sessions.prompt_sent(params).await
    }

    async fn cancel_session(
        &self,
        params: SessionCancelParams,
    ) -> Result<SessionCancelResponse, RpcError> {
        self.sessions.cancel(params).await
    }

    async fn steer_session_query(
        &self,
        query: rho_protocol::SessionSteerQuery,
    ) -> Result<SessionSteerResponse, RpcError> {
        self.sessions.steer(query).await
    }

    async fn unsteer_session(
        &self,
        params: SessionUnsteerParams,
    ) -> Result<SessionUnsteerResponse, RpcError> {
        self.sessions.unsteer(params).await
    }

    async fn answer_session_query(
        &self,
        query: rho_protocol::SessionAnswerQuery,
    ) -> Result<SessionAnswerResponse, RpcError> {
        self.sessions.answer(query).await
    }

    async fn answer_question(
        &self,
        params: rho_protocol::SessionAnswerQuestionParams,
    ) -> Result<rho_protocol::SessionAnswerQuestionResponse, RpcError> {
        self.sessions.answer_question(params).await
    }

    async fn answer_question_by_agent(
        &self,
        params: rho_protocol::SessionAnswerQuestionByAgentParams,
    ) -> Result<rho_protocol::SessionAnswerQuestionByAgentResponse, RpcError> {
        self.sessions.answer_question_by_agent(params).await
    }

    async fn surface_action(
        &self,
        params: SessionSurfaceActionParams,
    ) -> Result<SessionSurfaceActionResponse, RpcError> {
        self.sessions.surface_action(params).await
    }

    async fn hold_session(
        &self,
        params: SessionHoldParams,
    ) -> Result<SessionHoldResponse, RpcError> {
        self.sessions.hold(params).await
    }

    async fn session_processes(
        &self,
        params: rho_protocol::SessionProcessesParams,
    ) -> Result<rho_protocol::SessionProcessesResponse, RpcError> {
        self.sessions.processes(params).await
    }

    async fn answer_session_background_list(
        &self,
    ) -> Result<rho_protocol::SessionBackgroundListAnswer, RpcError> {
        Ok(self.sessions.background_list())
    }

    async fn session_background_stop(
        &self,
        params: rho_protocol::SessionBackgroundStopParams,
    ) -> Result<rho_protocol::SessionBackgroundStopResponse, RpcError> {
        self.sessions.background_stop(params).await
    }

    async fn session_background_hold(
        &self,
        params: rho_protocol::SessionBackgroundHoldParams,
    ) -> Result<rho_protocol::SessionBackgroundHoldResponse, RpcError> {
        self.sessions.background_hold(params).await
    }

    async fn session_background_ended(
        &self,
        params: rho_protocol::SessionBackgroundEndedParams,
    ) -> Result<rho_protocol::SessionBackgroundEndedResponse, RpcError> {
        self.sessions.background_ended(&params)
    }

    async fn list_session_pull_requests(
        &self,
        params: rho_protocol::SessionPullRequestListParams,
    ) -> Result<rho_protocol::SessionPullRequestListResponse, RpcError> {
        self.sessions.pull_request_list(params, unix_ms()).await
    }

    async fn show_session_pull_request(
        &self,
        params: rho_protocol::SessionPullRequestShowParams,
    ) -> Result<rho_protocol::SessionPullRequestShowResponse, RpcError> {
        self.sessions.pull_request_show(params, unix_ms()).await
    }

    async fn link_session_pull_request(
        &self,
        params: rho_protocol::SessionPullRequestLinkParams,
    ) -> Result<rho_protocol::SessionPullRequestLinkResponse, RpcError> {
        self.sessions.pull_request_link(params, unix_ms()).await
    }

    async fn unlink_session_pull_request(
        &self,
        params: rho_protocol::SessionPullRequestUnlinkParams,
    ) -> Result<rho_protocol::SessionPullRequestUnlinkResponse, RpcError> {
        self.sessions.pull_request_unlink(params, unix_ms()).await
    }

    async fn answer_session_mcp(
        &self,
        params: rho_protocol::SessionMcpParams,
    ) -> Result<rho_protocol::SessionMcpInventoryAnswer, RpcError> {
        self.sessions.mcp(params).await
    }

    async fn session_mcp_catalog(
        &self,
        params: rho_protocol::SessionMcpCatalogParams,
    ) -> Result<rho_protocol::SessionMcpCatalog, RpcError> {
        self.sessions.mcp_catalog(params).await
    }

    async fn session_mcp_resource(
        &self,
        params: rho_protocol::SessionMcpResourceParams,
    ) -> Result<rho_protocol::SessionMcpResourceResponse, RpcError> {
        self.sessions.mcp_resource(params).await
    }

    async fn session_mcp_complete(
        &self,
        params: rho_protocol::SessionMcpCompleteParams,
    ) -> Result<rho_protocol::SessionMcpCompleteResponse, RpcError> {
        self.sessions.mcp_complete(params).await
    }

    async fn answer_session_mcp_reload(
        &self,
        params: rho_protocol::SessionMcpReloadParams,
    ) -> Result<rho_protocol::SessionMcpReloadAnswer, RpcError> {
        self.sessions.reload_mcp(params).await
    }

    async fn inspect_session(
        &self,
        params: rho_protocol::SessionInspectParams,
    ) -> Result<rho_protocol::SessionInspectResponse, RpcError> {
        self.sessions.inspect(params).await
    }

    async fn report_session(
        &self,
        params: rho_protocol::SessionReportParams,
    ) -> Result<rho_protocol::SessionReportResponse, RpcError> {
        self.sessions.report(params).await
    }

    async fn session_tree(
        &self,
        params: rho_protocol::SessionTreeParams,
    ) -> Result<rho_protocol::SessionTreeResponse, RpcError> {
        self.sessions.tree(params).await
    }

    async fn preview_session_rewind(
        &self,
        params: rho_protocol::SessionRewindPreviewParams,
    ) -> Result<rho_protocol::SessionRewindPreviewResponse, RpcError> {
        self.sessions.rewind_preview(params).await
    }

    async fn rewind_session(
        &self,
        params: rho_protocol::SessionRewindParams,
    ) -> Result<rho_protocol::SessionRewindResponse, RpcError> {
        self.sessions.rewind(params).await
    }

    async fn refresh_session_commands(
        &self,
        params: rho_protocol::SessionCommandsRefreshParams,
    ) -> Result<rho_protocol::SessionCommandsRefreshResponse, RpcError> {
        self.sessions.refresh_commands(params).await
    }

    async fn reload_session_hooks(
        &self,
        params: rho_protocol::SessionHooksReloadParams,
    ) -> Result<rho_protocol::SessionHooksReloadResponse, RpcError> {
        self.sessions.reload_hooks(params).await
    }

    async fn configure_session(
        &self,
        params: SessionConfigureParams,
    ) -> Result<SessionConfigureResponse, RpcError> {
        self.sessions.configure(params).await
    }

    async fn attach_session(
        &self,
        params: SessionAttachParams,
    ) -> Result<(SessionAttachResponse, Subscription), RpcError> {
        let (answer, subscription) = self.sessions.attach(params.into()).await?;
        Ok((answer.response, subscription))
    }

    async fn attach_session_query(
        &self,
        query: SessionAttachQuery,
    ) -> Result<(SessionAttachAnswer, Subscription), RpcError> {
        self.sessions.attach(query).await
    }

    async fn observe_session(
        &self,
        params: SessionObserveParams,
    ) -> Result<(SessionAttachResponse, Subscription), RpcError> {
        let (answer, subscription) = self.sessions.observe(params.into()).await?;
        Ok((answer.response, subscription))
    }

    async fn observe_session_query(
        &self,
        query: SessionObserveQuery,
    ) -> Result<(SessionAttachAnswer, Subscription), RpcError> {
        self.sessions.observe(query).await
    }

    async fn session_history(
        &self,
        params: SessionHistoryParams,
    ) -> Result<SessionHistoryResponse, RpcError> {
        self.sessions.history(params).await
    }

    async fn session_tool_output(
        &self,
        params: SessionToolOutputParams,
    ) -> Result<SessionToolOutputResponse, RpcError> {
        self.sessions.tool_output(params).await
    }

    async fn list_sessions(
        &self,
        params: SessionListParams,
    ) -> Result<SessionListResponse, RpcError> {
        self.sessions.list(params).await
    }

    async fn list_sessions_detailed(
        &self,
        params: SessionListParams,
    ) -> Result<SessionListDetailedResponse, RpcError> {
        self.sessions.list_detailed(params).await
    }

    async fn list_owned_sessions(
        &self,
        params: SessionOwnedParams,
    ) -> Result<SessionOwnedResponse, RpcError> {
        self.sessions.list_owned(params).await
    }

    async fn search_sessions(
        &self,
        params: SessionSearchParams,
    ) -> Result<SessionSearchResponse, RpcError> {
        self.sessions.search(params).await
    }

    async fn rename_session(
        &self,
        params: SessionRenameParams,
    ) -> Result<SessionRenameResponse, RpcError> {
        self.sessions.rename(params).await
    }

    async fn mark_session(
        &self,
        params: SessionMarkParams,
    ) -> Result<SessionMarkResponse, RpcError> {
        self.sessions.mark(params).await
    }

    async fn see_session(
        &self,
        params: SessionSeenParams,
    ) -> Result<SessionSeenResponse, RpcError> {
        self.sessions.see(params).await
    }

    async fn delete_session(
        &self,
        params: SessionDeleteParams,
    ) -> Result<SessionDeleteResponse, RpcError> {
        self.sessions.delete(params).await
    }

    async fn list_jobs(&self) -> JobListResponse {
        job_feed::list(&self.jobs, &self.sessions)
    }

    async fn watch_jobs(&self) -> Option<JobWatch> {
        Some(self.job_feed.follow())
    }

    async fn prune_worktrees(
        &self,
        params: WorktreePruneParams,
    ) -> Result<WorktreePruneResponse, RpcError> {
        let WorktreePruneParams { dry_run, measure } = params;
        let prune = match dry_run {
            true => Prune::DryRun,
            false => Prune::Now,
        };
        // Only a dry run measures, so a pass never walks what it removes.
        let pass = Pass {
            prune,
            measure: measure && dry_run,
        };
        Ok(WorktreePruneResponse {
            worktrees: self.sessions.prune_worktrees(pass).await?,
        })
    }

    // A credential write changes the models every session may switch to.
    async fn save_auth_key(&self, params: AuthKeyParams) -> Result<AuthKeyResponse, RpcError> {
        let saved = auth::save_key(params).await?;
        auth::credentials_changed(&self.sessions).await;
        Ok(saved)
    }

    async fn logout_auth(&self, params: AuthLogoutParams) -> Result<AuthLogoutResponse, RpcError> {
        let logged_out = auth::logout(params).await?;
        auth::credentials_changed(&self.sessions).await;
        Ok(logged_out)
    }

    async fn list_auths(&self, params: AuthListParams) -> Result<AuthListResponse, RpcError> {
        auth::list(params).await
    }

    async fn login(
        &self,
        params: AuthLoginParams,
    ) -> Result<(AuthLoginResponse, LoginStream), RpcError> {
        self.logins.start(params, Arc::clone(&self.sessions)).await
    }

    async fn cancel_login(
        &self,
        params: AuthLoginCancelParams,
    ) -> Result<AuthLoginCancelResponse, RpcError> {
        self.logins.cancel(params)
    }

    async fn choose_store(
        &self,
        params: AuthChooseStoreParams,
    ) -> Result<AuthChooseStoreResponse, RpcError> {
        store::choose(params, self.store_environment, &self.sessions).await
    }

    // A build without the browser answers these `MethodNotFound`, the
    // `Service` defaults.
    #[cfg(feature = "browser")]
    async fn watch_browser(
        &self,
        params: rho_protocol::BrowserWatchParams,
    ) -> Result<
        (
            rho_protocol::BrowserWatchResponse,
            rho_protocol::BrowserFrames,
        ),
        RpcError,
    > {
        self.sessions.watch_browser(params).await
    }

    #[cfg(feature = "browser")]
    async fn ack_browser_frame(
        &self,
        params: rho_protocol::BrowserFrameAckParams,
    ) -> Result<rho_protocol::BrowserFrameAckResponse, RpcError> {
        self.sessions.ack_browser_frame(params)
    }

    #[cfg(feature = "browser")]
    async fn unwatch_browser(
        &self,
        params: rho_protocol::BrowserUnwatchParams,
    ) -> Result<rho_protocol::BrowserUnwatchResponse, RpcError> {
        Ok(self.sessions.unwatch_browser(params))
    }

    #[cfg(feature = "browser")]
    async fn control_browser_from(
        &self,
        connection: rho_protocol::ConnectionId,
        params: rho_protocol::BrowserControlParams,
    ) -> Result<rho_protocol::BrowserControlResponse, RpcError> {
        self.sessions.control_browser(connection, params).await
    }

    #[cfg(feature = "browser")]
    async fn browser_input(
        &self,
        params: rho_protocol::BrowserInputParams,
    ) -> Result<rho_protocol::BrowserInputResponse, RpcError> {
        self.sessions.browser_input(params).await
    }

    #[cfg(feature = "browser")]
    async fn navigate_browser(
        &self,
        params: rho_protocol::BrowserNavigateParams,
    ) -> Result<rho_protocol::BrowserNavigateResponse, RpcError> {
        self.sessions.navigate_browser(params).await
    }

    #[cfg(feature = "browser")]
    async fn browser_tab(
        &self,
        params: rho_protocol::BrowserTabParams,
    ) -> Result<rho_protocol::BrowserTabResponse, RpcError> {
        self.sessions.browser_tab(params).await
    }

    #[cfg(feature = "browser")]
    async fn browser_viewport(
        &self,
        params: rho_protocol::BrowserViewportParams,
    ) -> Result<rho_protocol::BrowserViewportResponse, RpcError> {
        self.sessions.browser_viewport(params).await
    }

    #[cfg(feature = "browser")]
    async fn close_browser(
        &self,
        params: rho_protocol::BrowserCloseParams,
    ) -> Result<rho_protocol::BrowserCloseResponse, RpcError> {
        self.sessions.close_browser(params).await
    }
}
