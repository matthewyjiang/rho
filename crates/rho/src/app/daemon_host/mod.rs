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
//! clients pick models from (`models.rs`), and lists the MCP servers and
//! hooks its configuration sets up without a session (`configured.rs`). It
//! re-executes the daemon in place on `rho/daemon/restart` and once a
//! replaced executable finds it idle (`upgrade.rs`, #1713), and the daemon
//! it re-executes continues the session turns that restart interrupted
//! (`sessions/restart_resume.rs`).

use std::{
    collections::BTreeSet,
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use rho_protocol::DaemonStatusAnswer;
use rho_protocol::{
    AuthChooseStoreParams, AuthChooseStoreResponse, AuthKeyParams, AuthKeyResponse, AuthListParams,
    AuthListResponse, AuthLoginCancelParams, AuthLoginCancelResponse, AuthLoginParams,
    AuthLoginResponse, AuthLogoutParams, AuthLogoutResponse, BuildId, ClientInfo, ConfigGetParams,
    ConfigRegisterParams, ConfigRegisterResponse, ConfigSchema, ConfigSetParams, ConfigSetResponse,
    ConfigTableGetParams, ConfigTableGetResponse, ConfigTableSetParams, ConfigTableSetResponse,
    ConfigWatch, DaemonEnding, DaemonFeature, DaemonStatus, DetachReason, HooksFileGetParams,
    HooksFileGetResponse, HooksFileSetParams, HooksFileSetResponse, HooksListParams,
    HooksListResponse, JobListResponse, LoginStream, McpConfigGetParams, McpConfigGetResponse,
    McpConfigSetParams, McpConfigSetResponse, McpListParams, McpListResponse,
    McpSecretDeleteParams, McpSecretDeleteResponse, McpSecretSetParams, McpSecretSetResponse,
    ModelListParams, ModelRefreshParams, ModelRefreshResponse, ModelWatch, PendingUpgrade,
    ProtocolVersion, ReplaceParams, ReplaceResponse, RestartCost, RpcError, Service,
    SessionAnswerParams, SessionAnswerResponse, SessionAttachParams, SessionAttachResponse,
    SessionCancelParams, SessionCancelResponse, SessionConfigureParams, SessionConfigureResponse,
    SessionDeleteParams, SessionDeleteResponse, SessionForkParams, SessionForkResponse,
    SessionHoldParams, SessionHoldResponse, SessionListDetailedResponse, SessionListParams,
    SessionListResponse, SessionMarkParams, SessionMarkResponse, SessionNewParams,
    SessionNewResponse, SessionObserveParams, SessionPromptAnswer, SessionPromptParams,
    SessionPromptSentParams, SessionPromptSentResponse, SessionRenameParams, SessionRenameResponse,
    SessionSearchParams, SessionSearchResponse, SessionSteerParams, SessionSteerResponse,
    SessionSurfaceActionParams, SessionSurfaceActionResponse, SessionUnsteerParams,
    SessionUnsteerResponse, SettingsService, Subscription, WorktreePruneParams,
    WorktreePruneResponse, PROTOCOL_VERSION,
};
use rho_protocol::{
    PluginsInstallParams, PluginsInstallResponse, PluginsListParams, PluginsListResponse,
    PluginsRemoveParams, PluginsRemoveResponse, PluginsSetEnabledParams, PluginsSetEnabledResponse,
    PluginsUpdateParams, PluginsUpdateResponse,
};
use rho_protocol::{
    SyncCompareParams, SyncCompareResponse, SyncDiscardParams, SyncDiscardResponse,
    SyncExportParams, SyncExportResponse, SyncImportKeysParams, SyncImportKeysResponse,
    SyncRecipientParams, SyncRecipientResponse, SyncRevertParams, SyncRevertResponse,
    SyncStatusParams, SyncStatusResponse,
};
use rho_providers::credentials::CredentialStoreBackend;

use crate::{
    app::pull_requests::unix_ms,
    daemon::{DaemonLock, Ending, Executable, Shutdown},
};

mod auth;
mod configured;
mod hooks_file;
mod jobs;
mod logins;
mod mcp_secrets;
mod models;
mod plugins;
mod sessions;
mod settings;
mod store;
mod subagents;
mod sync;
mod upgrade;
mod wire;

use jobs::{JobRegistry, JobStore, JobSubject};
use logins::Logins;
use sessions::{worktree_stale, Pass, Prune, Sessions};
pub(super) use sessions::{DAEMON_COMMANDS, UNLOAD_IDLE_AFTER};
use upgrade::UPGRADE_CHECK_INTERVAL;
use upgrade::{Check, Upgrades, Watch};

/// How often the daemon prunes session worktrees, after the pass it runs
/// at start.
//
// Policy: once a day, as the cleanup proposal Matt approved in #1917 says.
// A pass runs git on each kept worktree, so it does not run per listing.
const WORKTREE_PRUNE_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// How long after the daemon starts its first worktree pass runs.
//
// Tripwire, not measured to the millisecond: a client that starts the
// daemon, as `rho worktrees prune` can, sends its request well under a
// second after the daemon answers (each e2e prune test runs in about 1 s
// whole), so its own pass removes, and reports, what the daemon's would
// have. The daemon's pass skips sessions used within the last day, so
// waiting a minute delays nothing it would remove.
const WORKTREE_PRUNE_AFTER_START: Duration = Duration::from_secs(60);

/// How the daemon process started, which decides whether it continues the
/// turns its predecessor's restart interrupted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Startup {
    /// Anew: after a stop, a crash, or a restart that exited instead of
    /// re-executing, as one whose turns did not save in time does.
    Fresh,
    /// Run by its predecessor's restart in place, `rho daemon restart` or
    /// an upgrade, which handed it the daemon lock (`--exec-handoff`).
    RestartedInPlace,
}

/// The daemon's job records, opened before the daemon binds its socket, so
/// a daemon that cannot keep records stops before any client reaches it.
pub(super) struct JobRecords {
    jobs: Arc<JobRegistry>,
    /// The sessions whose turn the restart that ran this daemon interrupted,
    /// which it continues; none for a [`Startup::Fresh`] daemon.
    interrupted_by_restart: Vec<rho_sdk::SessionId>,
}

impl JobRecords {
    /// Opens the records in the daemon's `state_dir`, for a daemon that
    /// started as `startup` says. Opening rewrites the records of turns an
    /// earlier daemon left open, and clears the marks of the turns a restart
    /// interrupted, so it takes the daemon lock, which guards that
    /// directory, as proof the caller holds it.
    pub(super) fn open(_held: &DaemonLock, state_dir: &Path, startup: Startup) -> io::Result<Self> {
        let store = JobStore::open(state_dir)?;
        let jobs = JobRegistry::open(store);
        // Taken at every start, so only the daemon a restart re-executed
        // continues what that restart interrupted, and only once.
        let marked = jobs.take_restart_interrupted();
        let interrupted_by_restart = match startup {
            Startup::Fresh => Vec::new(),
            Startup::RestartedInPlace => marked,
        };
        Ok(Self {
            jobs: Arc::new(jobs),
            interrupted_by_restart,
        })
    }
}

/// The daemon's protocol service.
pub(super) struct DaemonHost {
    socket: PathBuf,
    started_at: u64,
    started: Instant,
    shutdown: Shutdown,
    jobs: Arc<JobRegistry>,
    /// Shared with the logins, which refresh the sessions' options once
    /// they saved a credential.
    sessions: Arc<Sessions>,
    logins: Arc<Logins>,
    plugins: plugins::Plugins,
    hooks_file: hooks_file::HooksFileStore,
    upgrades: Upgrades,
    /// Connections whose handshake the daemon accepted and that have not
    /// left: the clients a restart would disconnect.
    clients: AtomicU64,
    /// `RHO_CREDENTIAL_STORE` in the daemon's environment, parsed once at
    /// startup, which refuses a value it does not know.
    store_environment: Option<CredentialStoreBackend>,
    /// The one-time keys `rho/sync/recipient` issued.
    sync: sync::SecretSync,
}

impl DaemonHost {
    /// A host for the daemon of `rho_home` listening on `socket` since
    /// `started_at` (Unix seconds), keeping its jobs in `jobs`, with
    /// `store_environment` its parsed `RHO_CREDENTIAL_STORE`.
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
    ) -> Self {
        let forge = Arc::new(crate::app::pull_requests::GhCli::default());
        let sessions = Sessions::new(Arc::clone(&jobs), rho_home, forge);
        sessions.resume_after_restart(interrupted_by_restart);
        Self {
            socket,
            started_at,
            started: Instant::now(),
            sessions,
            logins: Arc::new(Logins::new()),
            plugins: plugins::Plugins::new(rho_home.to_path_buf()),
            hooks_file: hooks_file::HooksFileStore::new(rho_home),
            upgrades: Upgrades::default(),
            clients: AtomicU64::new(0),
            shutdown,
            jobs,
            store_environment,
            sync: sync::SecretSync::default(),
        }
    }

    /// Starts the daemon's stop: refuses new sessions and prompts, detaches
    /// every attached client as `daemon_stopping`, then requests the
    /// transport's `shutdown`, which closes the connections, each told how
    /// the daemon ends (`rho/daemon/stopping`). How every stop begins, from
    /// `rho/daemon/stop` or a signal.
    pub(super) fn begin_stop(&self) {
        self.begin(Ending::Stop);
    }

    /// Starts the daemon's restart, as [`Self::begin_stop`] starts its stop
    /// but telling clients `restarting`; the caller re-executes the daemon
    /// once its turns are stopped. The session turns it interrupts that may
    /// continue are marked for the re-executed daemon to continue (see
    /// `sessions/restart_resume.rs`).
    pub(super) fn begin_restart(&self) {
        self.begin(Ending::Restart);
    }

    /// Starts the daemon's stop for a client that has another daemon take
    /// its place, as [`Self::begin_stop`] does but telling clients so.
    fn begin_replace(&self) {
        self.begin(Ending::Replace);
    }

    fn begin(&self, ending: Ending) {
        self.shutdown.request(ending, |ending| {
            // Before any turn stops, so the registry records each turn the
            // stop interrupts as this ending leaves it.
            self.jobs.stopping_for(ending);
            self.sessions.begin_stop(match ending {
                Ending::Stop | Ending::Replace => DetachReason::DaemonStopping,
                Ending::Restart => DetachReason::Restarting,
            });
        });
    }

    /// Claims the daemon idle for an upgrade, unless anything would be cut
    /// short; once claimed, the restart follows at once. Closing the job
    /// registry is the claim: no turn starts after it. It closes only if no
    /// job went in progress since the daemon was found idle, before the
    /// other checks, so a turn that began and ended meanwhile cannot leave
    /// work those checks missed. Background work and subagents both start in
    /// a turn; only a login or a settings change sent between the checks and
    /// the close escapes them, and the restart then ends it as a stop would.
    fn claim_idle(&self) -> bool {
        let Some(idle) = self.jobs.idle() else {
            return false;
        };
        self.work_outside_jobs() == 0 && self.jobs.close_if_still(idle)
    }

    /// What a restart would cut short besides jobs in progress: logins
    /// under way and sessions with work of their own. An upgrade waits for
    /// it, and a newer client is told of it, so both count it here.
    fn work_outside_jobs(&self) -> usize {
        self.logins.under_way() + self.sessions.upgrade_blockers()
    }

    /// Everything a restart would cut short, which an upgrade waits for.
    fn in_progress(&self) -> u64 {
        u64::try_from(self.jobs.in_progress() + self.work_outside_jobs()).unwrap_or(u64::MAX)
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

    /// Restarts the daemon once `executable` was replaced and nothing would
    /// be cut short, checking every [`UPGRADE_CHECK_INTERVAL`]; ends once
    /// the daemon stops.
    pub(super) async fn upgrade_when_replaced(&self, executable: &Executable) {
        let mut checks = tokio::time::interval(UPGRADE_CHECK_INTERVAL);
        checks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut watch = Watch::default();
        loop {
            tokio::select! {
                () = self.upgrades.next_check(&mut checks) => {}
                () = self.shutdown.requested() => return,
            }
            if self.upgrades.check(executable, &mut watch).await == Check::Upgrade
                && self.claim_idle()
            {
                tracing::info!("upgrading in place");
                self.begin_restart();
                return;
            }
        }
    }

    /// Unloads each session once it sat idle for `grace`, or discards it
    /// when it saved nothing, until the daemon starts stopping (#1661).
    pub(super) async fn unload_idle_sessions(&self, grace: Duration) {
        self.sessions.unload_idle(grace).await;
    }

    /// Deletes the sync journal if it expired while the daemon was down.
    pub(super) async fn sweep_sync_journal(&self) {
        self.sync.sweep_journal().await;
    }

    /// Polls the sessions' pull requests, tells their clients when they
    /// change, and marks a session done when the last of those linked to it
    /// merges, until the daemon starts stopping.
    pub(super) async fn poll_pull_requests(&self) {
        self.sessions.poll_pull_requests().await;
    }

    /// Prunes the worktrees [`WORKTREE_PRUNE_AFTER_START`] after
    /// the daemon starts and every [`WORKTREE_PRUNE_INTERVAL`] after that,
    /// until the daemon starts stopping.
    pub(super) async fn prune_worktrees_daily(&self) {
        let mut wait = WORKTREE_PRUNE_AFTER_START;
        loop {
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.shutdown.requested() => return,
            }
            let pass = Pass {
                prune: Prune::Daily,
                measure: false,
            };
            self.sessions.prune_worktrees(pass).await;
            wait = WORKTREE_PRUNE_INTERVAL;
        }
    }

    /// Stops the turns under way, waits for them to save, and records
    /// them interrupted; the wait's budget runs from `stop_requested`. Call
    /// once the transport stopped serving, before releasing the daemon lock.
    /// Returns whether all of it finished in time: a turn stuck past the
    /// budget still holds processes only exiting ends.
    pub(super) async fn stop_sessions(&self, stop_requested: tokio::time::Instant) -> bool {
        self.sessions.stop(stop_requested).await
    }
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
        DaemonStatusAnswer::new(self.status().await, Some(others))
    }

    fn hello(&self, client: &ClientInfo) {
        self.clients.fetch_add(1, Ordering::Relaxed);
        self.upgrades.heard(client);
    }

    fn left(&self) {
        self.clients.fetch_sub(1, Ordering::Relaxed);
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

    async fn new_session(&self, params: SessionNewParams) -> Result<SessionNewResponse, RpcError> {
        self.sessions.open_new(params).await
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

    fn features(&self) -> BTreeSet<DaemonFeature> {
        BTreeSet::from([
            DaemonFeature::PromptRetries,
            DaemonFeature::SystemPrompts,
            DaemonFeature::StoppingNotice,
        ])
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

    async fn steer_session(
        &self,
        params: SessionSteerParams,
    ) -> Result<SessionSteerResponse, RpcError> {
        self.sessions.steer(params).await
    }

    async fn unsteer_session(
        &self,
        params: SessionUnsteerParams,
    ) -> Result<SessionUnsteerResponse, RpcError> {
        self.sessions.unsteer(params).await
    }

    async fn answer_session(
        &self,
        params: SessionAnswerParams,
    ) -> Result<SessionAnswerResponse, RpcError> {
        self.sessions.answer(params).await
    }

    async fn answer_question(
        &self,
        params: rho_protocol::SessionAnswerQuestionParams,
    ) -> Result<rho_protocol::SessionAnswerQuestionResponse, RpcError> {
        self.sessions.answer_question(params).await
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

    async fn session_mcp(
        &self,
        params: rho_protocol::SessionMcpParams,
    ) -> Result<rho_protocol::SessionMcpInventory, RpcError> {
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

    async fn session_mcp_reload(
        &self,
        params: rho_protocol::SessionMcpReloadParams,
    ) -> Result<rho_protocol::SessionMcpReloadResponse, RpcError> {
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
        self.sessions.attach(params).await
    }

    async fn observe_session(
        &self,
        params: SessionObserveParams,
    ) -> Result<(SessionAttachResponse, Subscription), RpcError> {
        self.sessions.observe(params).await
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

    async fn delete_session(
        &self,
        params: SessionDeleteParams,
    ) -> Result<SessionDeleteResponse, RpcError> {
        self.sessions.delete(params).await
    }

    async fn list_jobs(&self) -> JobListResponse {
        // A drive marks its run finished before its job ends, so a job read
        // first that has ended is already in the tracker read second.
        let records = self.jobs.list();
        let undelivered = self.sessions.undelivered_workflow_runs();
        let in_use = self.sessions.worktrees_in_use(&records);
        let now = jobs::unix_now();
        JobListResponse {
            jobs: records
                .into_iter()
                .map(|record| {
                    let queue = self.sessions.subagents().queue_place(&record.id);
                    let live = match &record.subject {
                        JobSubject::Session { session } => self.sessions.session_live(session),
                        // Only the run under way: an ended run of the same
                        // session, as a workflow node that ran again has,
                        // is followed no more.
                        JobSubject::Subagent {
                            session: Some(session),
                            run: _,
                        } if record.state.in_progress() => {
                            self.sessions.subagents().feeds().live(session)
                        }
                        JobSubject::Subagent { .. } | JobSubject::Workflow { .. } => None,
                    };
                    let worktree_stale = worktree_stale(&record, &in_use, now);
                    wire::job_summary(record, queue, &undelivered, live, worktree_stale)
                })
                .collect(),
        }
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
            worktrees: self.sessions.prune_worktrees(pass).await,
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
}

impl SettingsService for DaemonHost {
    async fn config_schema(&self) -> Result<ConfigSchema, RpcError> {
        Ok(self.sessions.settings().schema())
    }

    async fn register_config(
        &self,
        params: ConfigRegisterParams,
    ) -> Result<ConfigRegisterResponse, RpcError> {
        self.sessions.settings().register(params).await
    }

    async fn get_config(&self, params: ConfigGetParams) -> Result<ConfigWatch, RpcError> {
        self.sessions.settings().get(params).await
    }

    async fn set_config(&self, params: ConfigSetParams) -> Result<ConfigSetResponse, RpcError> {
        self.sessions.settings().set(params).await
    }

    async fn get_config_table(
        &self,
        params: ConfigTableGetParams,
    ) -> Result<ConfigTableGetResponse, RpcError> {
        self.sessions.settings().get_table(params).await
    }

    async fn set_config_table(
        &self,
        params: ConfigTableSetParams,
    ) -> Result<ConfigTableSetResponse, RpcError> {
        self.sessions.settings().set_table(params).await
    }

    async fn list_models(&self, params: ModelListParams) -> Result<ModelWatch, RpcError> {
        models::watch(params, &self.sessions).await
    }

    async fn refresh_models(
        &self,
        params: ModelRefreshParams,
    ) -> Result<ModelRefreshResponse, RpcError> {
        models::refresh(params, &self.sessions).await
    }

    async fn list_mcp_servers(&self, params: McpListParams) -> Result<McpListResponse, RpcError> {
        configured::mcp(params, self.sessions.settings()).await
    }

    async fn list_hooks(&self, params: HooksListParams) -> Result<HooksListResponse, RpcError> {
        configured::hooks(params)
    }

    async fn read_hooks_file(
        &self,
        _params: HooksFileGetParams,
    ) -> Result<HooksFileGetResponse, RpcError> {
        self.hooks_file.get()
    }

    async fn write_hooks_file(
        &self,
        params: HooksFileSetParams,
    ) -> Result<HooksFileSetResponse, RpcError> {
        self.hooks_file.set(params).await
    }

    async fn list_plugins(
        &self,
        params: PluginsListParams,
    ) -> Result<PluginsListResponse, RpcError> {
        self.plugins.list(params).await
    }

    async fn install_plugin(
        &self,
        params: PluginsInstallParams,
    ) -> Result<PluginsInstallResponse, RpcError> {
        self.plugins.install(params).await
    }

    async fn update_plugins(
        &self,
        params: PluginsUpdateParams,
    ) -> Result<PluginsUpdateResponse, RpcError> {
        self.plugins.update(params).await
    }

    async fn set_plugin_enabled(
        &self,
        params: PluginsSetEnabledParams,
    ) -> Result<PluginsSetEnabledResponse, RpcError> {
        self.plugins.set_enabled(params).await
    }

    async fn remove_plugin(
        &self,
        params: PluginsRemoveParams,
    ) -> Result<PluginsRemoveResponse, RpcError> {
        self.plugins.remove(params).await
    }

    async fn sync_recipient(
        &self,
        _params: SyncRecipientParams,
    ) -> Result<SyncRecipientResponse, RpcError> {
        Ok(self.sync.recipient())
    }

    async fn sync_export(&self, params: SyncExportParams) -> Result<SyncExportResponse, RpcError> {
        self.sync.export(params, self.sessions.settings()).await
    }

    async fn sync_compare(
        &self,
        params: SyncCompareParams,
    ) -> Result<SyncCompareResponse, RpcError> {
        self.sync.compare(params, self.sessions.settings()).await
    }

    async fn sync_import_keys(
        &self,
        params: SyncImportKeysParams,
    ) -> Result<SyncImportKeysResponse, RpcError> {
        self.sync.import_keys(params, &self.sessions).await
    }

    async fn sync_status(&self, params: SyncStatusParams) -> Result<SyncStatusResponse, RpcError> {
        self.sync.status(params, self.sessions.settings()).await
    }

    async fn sync_revert(&self, params: SyncRevertParams) -> Result<SyncRevertResponse, RpcError> {
        let reverted = self.sync.revert(params, self.sessions.settings()).await?;
        if reverted.key_restored {
            auth::credentials_changed(&self.sessions).await;
        }
        Ok(reverted.response)
    }

    async fn sync_discard(
        &self,
        params: SyncDiscardParams,
    ) -> Result<SyncDiscardResponse, RpcError> {
        self.sync.discard(params).await
    }

    async fn mcp_config_get(
        &self,
        _params: McpConfigGetParams,
    ) -> Result<McpConfigGetResponse, RpcError> {
        self.sessions.settings().mcp_config()
    }

    async fn mcp_config_set(
        &self,
        params: McpConfigSetParams,
    ) -> Result<McpConfigSetResponse, RpcError> {
        self.sync.set_mcp(params, self.sessions.settings()).await
    }

    async fn mcp_secret_set(
        &self,
        params: McpSecretSetParams,
    ) -> Result<McpSecretSetResponse, RpcError> {
        mcp_secrets::set(params).await
    }

    async fn mcp_secret_delete(
        &self,
        params: McpSecretDeleteParams,
    ) -> Result<McpSecretDeleteResponse, RpcError> {
        mcp_secrets::delete(params).await
    }
}
