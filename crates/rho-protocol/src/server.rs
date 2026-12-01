//! Daemon side of a connection: the handshake gate, concurrent dispatch,
//! session forwarding, and the single writer every outgoing message goes
//! through.

use std::{collections::BTreeSet, future::Future, sync::Arc, time::Duration};

use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{mpsc, watch},
    task::JoinSet,
};

use crate::methods::{DaemonStatusAnswer, ReplaceParams, ReplaceResponse, DAEMON_REPLACE};
use crate::server_codec::{encode_result, unsupported};
use crate::server_outbox::{Outbox, Outgoing, Responder};
use crate::server_route::{Connection, Route};
use crate::server_settings::{self, SettingsService};
use crate::server_streams::{attach, login};
use crate::{
    forward::{notification, Forwarders},
    login_relay::LoginStream,
    methods::{
        AuthChooseStoreParams, AuthChooseStoreResponse, AuthKeyParams, AuthKeyResponse,
        AuthListParams, AuthListResponse, AuthLoginCancelParams, AuthLoginCancelResponse,
        AuthLoginParams, AuthLoginResponse, AuthLogoutParams, AuthLogoutResponse, ClientInfo,
        DaemonStoppingNotification, DaemonStoppingParams, JobListResponse, SessionAnswerParams,
        SessionAnswerQuestionParams, SessionAnswerQuestionResponse, SessionAnswerResponse,
        SessionAttachParams, SessionAttachResponse, SessionBackgroundHoldParams,
        SessionBackgroundHoldResponse, SessionBackgroundListAnswer, SessionBackgroundListResponse,
        SessionBackgroundStopParams, SessionBackgroundStopResponse, SessionCancelParams,
        SessionCancelResponse, SessionConfigureParams, SessionConfigureResponse,
        SessionDeleteParams, SessionDeleteResponse, SessionDetach, SessionDetachParams,
        SessionDetachResponse, SessionForkParams, SessionForkResponse, SessionHoldParams,
        SessionHoldResponse, SessionHooksReloadParams, SessionHooksReloadResponse,
        SessionInspectParams, SessionInspectResponse, SessionListDetailedResponse,
        SessionListParams, SessionListResponse, SessionMarkParams, SessionMarkResponse,
        SessionMcpCatalog, SessionMcpCatalogParams, SessionMcpCompleteParams,
        SessionMcpCompleteResponse, SessionMcpInventory, SessionMcpParams, SessionMcpReloadParams,
        SessionMcpReloadResponse, SessionMcpResourceParams, SessionMcpResourceResponse,
        SessionNewParams, SessionNewResponse, SessionObserveParams, SessionProcessesParams,
        SessionProcessesResponse, SessionPromptAnswer, SessionPromptParams, SessionPromptResponse,
        SessionPromptSentParams, SessionPromptSentResponse, SessionPullRequestLinkParams,
        SessionPullRequestLinkResponse, SessionPullRequestListParams,
        SessionPullRequestListResponse, SessionPullRequestShowParams,
        SessionPullRequestShowResponse, SessionPullRequestUnlinkParams,
        SessionPullRequestUnlinkResponse, SessionRenameParams, SessionRenameResponse,
        SessionReportParams, SessionReportResponse, SessionRewindParams,
        SessionRewindPreviewParams, SessionRewindPreviewResponse, SessionRewindResponse,
        SessionSearchParams, SessionSearchResponse, SessionSteerParams, SessionSteerResponse,
        SessionSurfaceActionParams, SessionSurfaceActionResponse, SessionTreeParams,
        SessionTreeResponse, SessionUnsteerParams, SessionUnsteerResponse, WorktreePruneParams,
        WorktreePruneResponse, AUTH_CHOOSE_STORE, AUTH_KEY, AUTH_LIST, AUTH_LOGIN,
        AUTH_LOGIN_CANCEL, AUTH_LOGOUT, SESSION_ANSWER, SESSION_ANSWER_QUESTION, SESSION_ATTACH,
        SESSION_BACKGROUND_HOLD, SESSION_BACKGROUND_LIST, SESSION_BACKGROUND_STOP, SESSION_CANCEL,
        SESSION_CONFIGURE, SESSION_DELETE, SESSION_FORK, SESSION_HOLD, SESSION_HOOKS_RELOAD,
        SESSION_INSPECT, SESSION_LIST, SESSION_LIST_DETAILED, SESSION_MARK, SESSION_MCP,
        SESSION_MCP_CATALOG, SESSION_MCP_COMPLETE, SESSION_MCP_RELOAD, SESSION_MCP_RESOURCE,
        SESSION_NEW, SESSION_OBSERVE, SESSION_PROCESSES, SESSION_PROMPT, SESSION_PROMPT_SENT,
        SESSION_PULL_REQUEST_LINK, SESSION_PULL_REQUEST_LIST, SESSION_PULL_REQUEST_SHOW,
        SESSION_PULL_REQUEST_UNLINK, SESSION_RENAME, SESSION_REPORT, SESSION_REWIND,
        SESSION_REWIND_PREVIEW, SESSION_SEARCH, SESSION_STEER, SESSION_SURFACE_ACTION,
        SESSION_TREE, SESSION_UNSTEER, WORKTREE_PRUNE,
    },
    subscription::Subscription,
    BuildId, DaemonEnding, DaemonFeature, DaemonInfo, DaemonStatus, ErrorCode, FrameError, Message,
    MessageReader, MessageWriter, ProtocolVersion, Request, Response, RestartCost, RpcError,
};

/// The daemon's answers to post-handshake requests, one method per protocol
/// method.
///
/// [`serve_connection`] owns the protocol: framing, the hello gate, version
/// checks, params decoding, and concurrency. Implementors supply only daemon
/// behavior.
///
/// Each call runs in its own task, so calls overlap within a connection and
/// across connections; implementors synchronize their own state. Every call
/// the connection has read runs to completion, even after the peer leaves or
/// a write fails; only its answer may go unheard. A call should resolve once
/// its answer is known. Work that outlives a request belongs in a task the
/// implementor owns: a connection waits for its calls before it closes, even
/// at shutdown, so a call that never resolves keeps its connection, and a
/// stopping daemon, open.
///
/// A fallible method's error is sent to the client as is; use the
/// [`ErrorCode`] that names the failure.
///
/// Every fallible method, and every [`SettingsService`] method, answers
/// [`ErrorCode::MethodNotFound`] unless overridden, so a daemon that serves
/// part of the protocol, such as a test double, implements only what it
/// serves. The handshake hooks, status, stop, restart, and the job list
/// cannot fail, so every implementor answers them.
///
/// `rho/session/detach` has no method: the connection answers it by
/// dropping that session's [`Subscription`], which the publisher sees as
/// [`crate::Published::Gone`].
pub trait Service: SettingsService + Send + Sync {
    /// Called once a connection's `rho/hello` is accepted, before its answer
    /// is written, with the client the hello names. It runs in the
    /// connection's read loop, so it must return without waiting. Does
    /// nothing unless overridden.
    fn hello(&self, client: &ClientInfo) {
        let _ = client;
    }

    /// Called once a connection whose `rho/hello` was accepted stops
    /// reading, as its client leaves or the daemon shuts down; with
    /// [`Self::hello`], it lets an implementor count its connected clients.
    /// It must return without waiting. Does nothing unless overridden.
    fn left(&self) {}

    /// Called when the handshake refuses a client newer than the daemon,
    /// which speaks `client`. Returns what restarting the daemon would cost
    /// now, which the refusal carries ([`VersionMismatch::restart`]). That
    /// client may replace a daemon whose restart is free, so never report
    /// less than there is. The refused connection was never accepted, so it
    /// is not one of the clients a restart disconnects. It runs in the
    /// connection's read loop, so it must return without waiting.
    fn refused_newer(&self, client: ProtocolVersion) -> RestartCost;

    /// Called when the handshake accepts `client`, whose hello names
    /// `build`, another build than the daemon's ([`DaemonInfo::build`]).
    /// Returns what restarting the daemon would cost now, which the answer
    /// carries ([`HelloResponse::skew`]). It is called before
    /// [`Self::hello`], so that client is not one of the clients a restart
    /// disconnects. It runs in the connection's read loop, so it must
    /// return without waiting.
    fn skewed(&self, client: &ClientInfo, build: &BuildId) -> RestartCost;

    /// What the service does that a daemon of an earlier protocol minor
    /// may not, which every hello's answer names
    /// ([`HelloAnswer::features`]). None by default. It runs in the
    /// connection's read loop, so it must return without waiting.
    fn features(&self) -> BTreeSet<DaemonFeature> {
        BTreeSet::new()
    }

    /// How the daemon ends, which each connection whose hello was accepted
    /// tells its client in [`crate::methods::DAEMON_STOPPING`] once the
    /// `shutdown` future passed to [`serve_connection`] closed it; called
    /// once per such connection, after its forwarders ended. `None`, the
    /// default, tells nothing. A service that returns `Some` names
    /// [`DaemonFeature::StoppingNotice`] in [`Self::features`], so its
    /// clients know to expect it, and serves [`Self::replace`]. It must
    /// return without waiting.
    fn ending(&self) -> Option<DaemonEnding> {
        None
    }

    /// Answers `rho/daemon/status` unless [`Self::answer_status`] is
    /// overridden.
    fn status(&self) -> impl Future<Output = DaemonStatus> + Send;

    /// Answers `rho/daemon/status` as [`Self::status`] does, also counting
    /// the other connected clients ([`DaemonStatusAnswer`]). By default, the
    /// answer of [`Self::status`], which counts none. It is called after
    /// [`Self::hello`] for the asking connection, which a service counting
    /// with [`Self::hello`] and [`Self::left`] has counted, so it leaves that
    /// one out of `clients`.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add clients to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
    fn answer_status(&self) -> impl Future<Output = DaemonStatusAnswer> + Send {
        async move {
            DaemonStatusAnswer::new(self.status().await, /*clients*/ None)
        }
    }

    /// Handles `rho/daemon/stop`: begin a graceful shutdown, typically by
    /// resolving the `shutdown` future passed to [`serve_connection`]. The
    /// acknowledgement is written once this resolves, and that shutdown does
    /// not cancel it.
    fn stop(&self) -> impl Future<Output = ()> + Send;

    /// Handles `rho/daemon/restart`: begin re-executing the daemon in place,
    /// which, like a stop, resolves the `shutdown` future passed to
    /// [`serve_connection`]. The acknowledgement is written once this
    /// resolves, and that shutdown does not cancel it.
    fn restart(&self) -> impl Future<Output = ()> + Send;

    /// Handles `rho/daemon/replace`: begin a graceful shutdown as
    /// [`Self::stop`] does, for a client that has another daemon take this
    /// one's place, which [`Self::ending`] then reports as
    /// [`DaemonEnding::Replace`]. A service that names
    /// [`DaemonFeature::StoppingNotice`] must serve it: clients send it only
    /// to such a daemon. The acknowledgement is written once this resolves,
    /// and that shutdown does not cancel it.
    fn replace(
        &self,
        params: ReplaceParams,
    ) -> impl Future<Output = Result<ReplaceResponse, RpcError>> + Send {
        let _ = params;
        unsupported(DAEMON_REPLACE)
    }

    /// Handles `rho/session/new`: open a session and register its job.
    fn new_session(
        &self,
        params: SessionNewParams,
    ) -> impl Future<Output = Result<SessionNewResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_NEW)
    }

    /// Handles `rho/session/fork`: open a fork of a saved session and
    /// register its job.
    fn fork_session(
        &self,
        params: SessionForkParams,
    ) -> impl Future<Output = Result<SessionForkResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_FORK)
    }

    /// Handles `rho/session/prompt` unless [`Self::answer_prompt`] is
    /// overridden: start a turn the service runs in a task of its own,
    /// resolving once the turn has begun (see [`SessionPromptResponse`]).
    /// The turn outlives the request and the connection.
    fn prompt_session(
        &self,
        params: SessionPromptParams,
    ) -> impl Future<Output = Result<SessionPromptResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_PROMPT)
    }

    /// Handles `rho/session/prompt` as [`Self::prompt_session`] does, also
    /// naming the message the prompt inserted and whether it was sent
    /// again ([`SessionPromptAnswer`]). By default, the answer of
    /// [`Self::prompt_session`], which names neither.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add message and sent_again to SessionPromptResponse and remove SessionPromptAnswer, SessionPromptAnswered and Service::answer_prompt.
    fn answer_prompt(
        &self,
        params: SessionPromptParams,
    ) -> impl Future<Output = Result<SessionPromptAnswer, RpcError>> + Send {
        async move {
            let response = self.prompt_session(params).await?;
            Ok(SessionPromptAnswer::new(response, /*message*/ None))
        }
    }

    /// Handles `rho/session/prompt_sent`: how `rho/session/prompt` would
    /// answer a prompt sent again with the key, starting nothing. A service
    /// that serves it names [`DaemonFeature::PromptRetries`] in
    /// [`Self::features`].
    fn prompt_sent(
        &self,
        params: SessionPromptSentParams,
    ) -> impl Future<Output = Result<SessionPromptSentResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_PROMPT_SENT)
    }

    /// Handles `rho/session/cancel`: ask the session's turn in progress to
    /// stop, without waiting for it to end.
    fn cancel_session(
        &self,
        params: SessionCancelParams,
    ) -> impl Future<Output = Result<SessionCancelResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_CANCEL)
    }

    /// Handles `rho/session/steer`: queue input for the running turn,
    /// resolving once the turn accepted it, without waiting for the turn to
    /// apply it.
    fn steer_session(
        &self,
        params: SessionSteerParams,
    ) -> impl Future<Output = Result<SessionSteerResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_STEER)
    }

    /// Handles `rho/session/unsteer`: withdraw a steer the running turn has
    /// not applied yet, resolving with what became of it.
    fn unsteer_session(
        &self,
        params: SessionUnsteerParams,
    ) -> impl Future<Output = Result<SessionUnsteerResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_UNSTEER)
    }

    /// Handles `rho/session/answer`: hand the answer to the turn that
    /// waits for the request, if the request is still open.
    fn answer_session(
        &self,
        params: SessionAnswerParams,
    ) -> impl Future<Output = Result<SessionAnswerResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_ANSWER)
    }

    /// Handles `rho/session/answer_question`: hand a question's answer
    /// from the session that started the asking one to whoever asked, if
    /// the request is an open question and that session may answer it.
    fn answer_question(
        &self,
        params: SessionAnswerQuestionParams,
    ) -> impl Future<Output = Result<SessionAnswerQuestionResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_ANSWER_QUESTION)
    }

    /// Handles `rho/session/surface_action`: hand a user's action on an
    /// A2UI surface to the session that showed it.
    fn surface_action(
        &self,
        params: SessionSurfaceActionParams,
    ) -> impl Future<Output = Result<SessionSurfaceActionResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_SURFACE_ACTION)
    }

    /// Handles `rho/session/hold`: stop an open request's timeout, so it
    /// waits for an answer.
    fn hold_session(
        &self,
        params: SessionHoldParams,
    ) -> impl Future<Output = Result<SessionHoldResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_HOLD)
    }

    /// Handles `rho/session/configure`: apply one change to the session's
    /// settings between its turns, once the turn under way ends, and answer
    /// with its options then.
    fn configure_session(
        &self,
        params: SessionConfigureParams,
    ) -> impl Future<Output = Result<SessionConfigureResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_CONFIGURE)
    }

    /// Read the loaded session's MCP inventory without waiting for a turn.
    fn session_mcp(
        &self,
        params: SessionMcpParams,
    ) -> impl Future<Output = Result<SessionMcpInventory, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_MCP)
    }

    /// Handles `rho/session/mcp/catalog`: list the prompts and resources the
    /// loaded session's MCP servers offer, without waiting for a turn.
    fn session_mcp_catalog(
        &self,
        params: SessionMcpCatalogParams,
    ) -> impl Future<Output = Result<SessionMcpCatalog, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_MCP_CATALOG)
    }

    /// Handles `rho/session/mcp/resource`: read one resource from one of the
    /// loaded session's MCP servers, without waiting for a turn.
    fn session_mcp_resource(
        &self,
        params: SessionMcpResourceParams,
    ) -> impl Future<Output = Result<SessionMcpResourceResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_MCP_RESOURCE)
    }

    /// Handles `rho/session/mcp/complete`: ask one of the loaded session's
    /// MCP servers for values of a prompt argument, without waiting for a
    /// turn.
    fn session_mcp_complete(
        &self,
        params: SessionMcpCompleteParams,
    ) -> impl Future<Output = Result<SessionMcpCompleteResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_MCP_COMPLETE)
    }

    /// Handles `rho/session/mcp/reload`: reconcile the loaded session's MCP
    /// servers with the config as it is now, between its turns.
    fn session_mcp_reload(
        &self,
        params: SessionMcpReloadParams,
    ) -> impl Future<Output = Result<SessionMcpReloadResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_MCP_RELOAD)
    }

    /// Handles `rho/session/processes`: read the loaded session's background
    /// processes, and one's retained output, without waiting for a turn.
    fn session_processes(
        &self,
        params: SessionProcessesParams,
    ) -> impl Future<Output = Result<SessionProcessesResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_PROCESSES)
    }

    /// Handles `rho/session/background/list` unless
    /// [`Self::answer_session_background_list`] is overridden: list the
    /// background work of every loaded session that has some.
    fn list_session_background(
        &self,
    ) -> impl Future<Output = Result<SessionBackgroundListResponse, RpcError>> + Send {
        unsupported(SESSION_BACKGROUND_LIST)
    }

    /// Handles `rho/session/background/list` as
    /// [`Self::list_session_background`] does, also saying which work each
    /// session waits on ([`SessionBackgroundListAnswer`]). By default, the
    /// answer of [`Self::list_session_background`], which says of none.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add awaited to BackgroundWork and remove SessionBackgroundListAnswer, ListedSessionBackground, ListedBackgroundWork, SessionBackgroundListAnswered and Service::answer_session_background_list.
    fn answer_session_background_list(
        &self,
    ) -> impl Future<Output = Result<SessionBackgroundListAnswer, RpcError>> + Send {
        async move { Ok(self.list_session_background().await?.into()) }
    }

    /// Handles `rho/session/background/stop`: stop one piece of the loaded
    /// session's background work.
    fn session_background_stop(
        &self,
        params: SessionBackgroundStopParams,
    ) -> impl Future<Output = Result<SessionBackgroundStopResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_BACKGROUND_STOP)
    }

    /// Handles `rho/session/background/hold`: hold the loaded session's
    /// background results for its next turn.
    fn session_background_hold(
        &self,
        params: SessionBackgroundHoldParams,
    ) -> impl Future<Output = Result<SessionBackgroundHoldResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_BACKGROUND_HOLD)
    }

    /// Handles `rho/session/pull_request/list`: lease and list the sessions' pull requests.
    fn list_session_pull_requests(
        &self,
        params: SessionPullRequestListParams,
    ) -> impl Future<Output = Result<SessionPullRequestListResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_PULL_REQUEST_LIST)
    }

    /// Handles `rho/session/pull_request/show`: lease and show one of a session's pull requests.
    fn show_session_pull_request(
        &self,
        params: SessionPullRequestShowParams,
    ) -> impl Future<Output = Result<SessionPullRequestShowResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_PULL_REQUEST_SHOW)
    }

    /// Handles `rho/session/pull_request/link`: link and save a pull request.
    fn link_session_pull_request(
        &self,
        params: SessionPullRequestLinkParams,
    ) -> impl Future<Output = Result<SessionPullRequestLinkResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_PULL_REQUEST_LINK)
    }

    /// Handles `rho/session/pull_request/unlink`: unlink a pull request.
    fn unlink_session_pull_request(
        &self,
        params: SessionPullRequestUnlinkParams,
    ) -> impl Future<Output = Result<SessionPullRequestUnlinkResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_PULL_REQUEST_UNLINK)
    }

    /// Handles `rho/session/inspect`: read a report about the loaded
    /// session between its turns, refusing while one runs.
    fn inspect_session(
        &self,
        params: SessionInspectParams,
    ) -> impl Future<Output = Result<SessionInspectResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_INSPECT)
    }

    /// Handles `rho/session/report`: read a report about the loaded session
    /// as typed data, between its turns, refusing while one runs.
    fn report_session(
        &self,
        params: SessionReportParams,
    ) -> impl Future<Output = Result<SessionReportResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_REPORT)
    }

    /// Handles `rho/session/tree`: list the loaded session's conversation
    /// tree and its turns' workspace checkpoints, between its turns,
    /// refusing while one runs.
    fn session_tree(
        &self,
        params: SessionTreeParams,
    ) -> impl Future<Output = Result<SessionTreeResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_TREE)
    }

    /// Handles `rho/session/rewind/preview`: say what rewinding a workspace
    /// checkpoint of the loaded session would do now, writing nothing,
    /// between its turns, refusing while one runs.
    fn preview_session_rewind(
        &self,
        params: SessionRewindPreviewParams,
    ) -> impl Future<Output = Result<SessionRewindPreviewResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_REWIND_PREVIEW)
    }

    /// Handles `rho/session/rewind`: rewind as a preview showed, held to its
    /// tip, and say what became of each file and of the conversation.
    fn rewind_session(
        &self,
        params: SessionRewindParams,
    ) -> impl Future<Output = Result<SessionRewindResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_REWIND)
    }

    /// Handles `rho/session/hooks/reload`: reload the loaded session's
    /// hooks from their files, between its turns, refusing while one runs.
    fn reload_session_hooks(
        &self,
        params: SessionHooksReloadParams,
    ) -> impl Future<Output = Result<SessionHooksReloadResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_HOOKS_RELOAD)
    }

    /// Handles `rho/session/attach`: subscribe this connection to the
    /// session's events (see [`crate::subscription()`]). The connection sends
    /// the response, then forwards the subscription's events until the
    /// publisher ends it, the client detaches or attaches the session again,
    /// or the connection ends. Events published before this resolves follow
    /// the response.
    fn attach_session(
        &self,
        params: SessionAttachParams,
    ) -> impl Future<Output = Result<(SessionAttachResponse, Subscription), RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_ATTACH)
    }

    /// Handles `rho/session/observe`: subscribe this connection to the
    /// session's events as [`Self::attach_session`] does, without loading a
    /// session that is not loaded; the connection forwards them the same
    /// way.
    fn observe_session(
        &self,
        params: SessionObserveParams,
    ) -> impl Future<Output = Result<(SessionAttachResponse, Subscription), RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_OBSERVE)
    }

    /// Answers `rho/session/list`: a page of the saved sessions a person
    /// can resume.
    fn list_sessions(
        &self,
        params: SessionListParams,
    ) -> impl Future<Output = Result<SessionListResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_LIST)
    }

    /// Answers `rho/session/list_detailed`: a page of the saved sessions a
    /// person can resume, as [`Self::list_sessions`] answers, each with the
    /// agent it runs as and the session that started it.
    fn list_sessions_detailed(
        &self,
        params: SessionListParams,
    ) -> impl Future<Output = Result<SessionListDetailedResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_LIST_DETAILED)
    }

    /// Answers `rho/session/search`: a page of the saved sessions
    /// [`Self::list_sessions`] lists whose conversation holds every word of
    /// a query, each with its best matching messages.
    fn search_sessions(
        &self,
        params: SessionSearchParams,
    ) -> impl Future<Output = Result<SessionSearchResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_SEARCH)
    }

    /// Handles `rho/session/rename`: save a session's title and tell the
    /// clients attached to it.
    fn rename_session(
        &self,
        params: SessionRenameParams,
    ) -> impl Future<Output = Result<SessionRenameResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_RENAME)
    }

    /// Handles `rho/session/mark`: save or clear a session's mark and tell
    /// the clients attached to it.
    fn mark_session(
        &self,
        params: SessionMarkParams,
    ) -> impl Future<Output = Result<SessionMarkResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_MARK)
    }

    /// Handles `rho/session/delete`: unload the session, if loaded, and
    /// delete its files.
    fn delete_session(
        &self,
        params: SessionDeleteParams,
    ) -> impl Future<Output = Result<SessionDeleteResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_DELETE)
    }

    /// Answers `rho/job/list`.
    fn list_jobs(&self) -> impl Future<Output = JobListResponse> + Send;

    /// Handles `rho/worktree/prune`: remove the session worktrees that are
    /// safe to remove, or with `dry_run` only say which, and report each.
    fn prune_worktrees(
        &self,
        params: WorktreePruneParams,
    ) -> impl Future<Output = Result<WorktreePruneResponse, RpcError>> + Send {
        let _ = params;
        unsupported(WORKTREE_PRUNE)
    }

    /// Handles `rho/auth/key`: check the key with its provider and save it.
    /// The params hold a secret: never log them, nor an error that may
    /// quote the key.
    fn save_auth_key(
        &self,
        params: AuthKeyParams,
    ) -> impl Future<Output = Result<AuthKeyResponse, RpcError>> + Send {
        let _ = params;
        unsupported(AUTH_KEY)
    }

    /// Handles `rho/auth/logout`: delete the auth profile's saved
    /// credentials.
    fn logout_auth(
        &self,
        params: AuthLogoutParams,
    ) -> impl Future<Output = Result<AuthLogoutResponse, RpcError>> + Send {
        let _ = params;
        unsupported(AUTH_LOGOUT)
    }

    /// Answers `rho/auth/list`: the auth profiles a client can sign in to.
    fn list_auths(
        &self,
        params: AuthListParams,
    ) -> impl Future<Output = Result<AuthListResponse, RpcError>> + Send {
        let _ = params;
        unsupported(AUTH_LIST)
    }

    /// Handles `rho/auth/login`: start the auth profile's interactive login
    /// in a task the service owns, which sends its prompt and end through
    /// the [`crate::LoginRelay`] whose [`LoginStream`] this returns (see
    /// [`crate::login_relay()`]). Resolve once the login started, not once
    /// it ends. The connection sends the response, then forwards the stream
    /// until the relay is gone or the connection ends, when it drops the
    /// stream: the login's client left, so the service should cancel it.
    fn login(
        &self,
        params: AuthLoginParams,
    ) -> impl Future<Output = Result<(AuthLoginResponse, LoginStream), RpcError>> + Send {
        let _ = params;
        unsupported(AUTH_LOGIN)
    }

    /// Handles `rho/auth/login_cancel`: ask the login to stop, without
    /// waiting for it to end.
    fn cancel_login(
        &self,
        params: AuthLoginCancelParams,
    ) -> impl Future<Output = Result<AuthLoginCancelResponse, RpcError>> + Send {
        let _ = params;
        unsupported(AUTH_LOGIN_CANCEL)
    }

    /// Handles `rho/auth/choose_store`: check that the store takes a
    /// secret, then keep provider credentials there.
    fn choose_store(
        &self,
        params: AuthChooseStoreParams,
    ) -> impl Future<Output = Result<AuthChooseStoreResponse, RpcError>> + Send {
        let _ = params;
        unsupported(AUTH_CHOOSE_STORE)
    }
}

/// How long a closing connection waits for its peer to take each message
/// before it gives up on the rest, so a client that stopped reading, such as
/// a suspended TUI, cannot hold the daemon's stop open.
//
// Measured: a client reading a Unix socket decoded 16 MiB of session event
// lines, as much as a session's whole replay buffer, in 92 ms; one line, at
// most `MAX_LINE_BYTES`, takes no longer. So this trips only on a peer that
// is not reading, and still leaves the stop most of its turn drain budget.
pub const CLOSE_GRACE: Duration = Duration::from_secs(1);

/// Serves one connection until the peer stops sending or `shutdown`
/// resolves.
///
/// Requests are read in order, and `rho/hello` is answered before the next
/// line is read, so nothing reaches `service` until the handshake succeeds.
/// A hello that names another build than `info`'s is accepted with a
/// [`HelloResponse::skew`], whose cost comes from [`Service::skewed`].
/// After it, each service request runs in its own task and is answered when
/// it completes: a slow request does not hold up later ones, and responses
/// may arrive out of order, paired with their requests by id. Every outgoing
/// message goes through one writer, so frames never interleave.
///
/// Requests also *run* concurrently, so a client that needs one request to
/// take effect before another sends the second only after the first's
/// response arrives.
///
/// `rho/auth/login` likewise answers, then forwards the login's prompt and
/// end as `rho/auth/login_prompt` and `rho/auth/login_finished`; the
/// connection's end drops the login's stream, which tells the login its
/// client left.
///
/// `rho/session/attach` and `rho/session/observe` answer, then forward the
/// session's events as `rho/session/event` notifications, and
/// `rho/session/detached` when the publisher closes with a reason. Attaching
/// or observing a session again replaces its forwarder; `rho/session/detach`
/// stops it. Events a forwarder queued come before the response that
/// replaced or stopped it, and none come after.
///
/// When the peer stops sending, a write fails, or `shutdown` resolves, the
/// connection stops reading, lets every request it has already read run to
/// completion, writes the responses it still can, and closes. That is how
/// the `rho/daemon/stop` acknowledgement reaches the client although the
/// stop itself resolves `shutdown`. Its forwarders send what their
/// publishers have already published, and the reason of each publisher
/// already closed, then end; they never wait for more, so a service that
/// closes its publishers before `shutdown` resolves tells every attached
/// client why it was detached. Once they ended, a connection that
/// `shutdown` closes, whose hello was accepted, sends `rho/daemon/stopping`
/// with the service's [`Service::ending`], if it has one, after them and
/// before only the responses still to come. Once it is closing, each write
/// must finish within [`CLOSE_GRACE`]; a peer that stops reading loses the
/// rest, and the connection ends with [`FrameError::Stalled`].
///
/// Recoverable protocol errors (bad JSON, invalid messages, unknown methods)
/// get an error response and the connection continues; framing errors end it
/// once the requests already read are answered.
///
/// # Panics
///
/// Outside a Tokio runtime, because each request runs in a spawned task.
pub async fn serve_connection<S, Svc>(
    stream: S,
    info: &DaemonInfo,
    service: Arc<Svc>,
    shutdown: impl Future<Output = ()>,
) -> Result<(), FrameError>
where
    S: AsyncRead + AsyncWrite,
    Svc: Service + 'static,
{
    let (reader, writer) = tokio::io::split(stream);
    let (outbox, inbox) = mpsc::unbounded_channel();
    let mut calls = JoinSet::new();
    let forwarders = Arc::new(Forwarders::new());
    let closing = watch::Sender::new(false);
    // The writer ends once every sender is gone (the reader's once its
    // forwarders ended, each forwarder's when the reader stops them, and
    // each call's when that call has answered) or a write fails.
    let (read, write) = tokio::join!(
        async {
            let read = read_requests(
                MessageReader::new(reader),
                info,
                Arc::clone(&service),
                &outbox,
                shutdown,
                &mut calls,
                &forwarders,
            )
            .await;
            closing.send_replace(true);
            // Unlike calls, forwarders end with the connection. A forwarder
            // waiting for queue room is freed once the writer gives up,
            // which drops the queued messages and their permits.
            forwarders.end_all().await;
            // After every notification the forwarders queued, such as each
            // session's detach reason. A send fails only once the writer
            // gave up; then nobody can hear it.
            if let Ok(Stopped::Shutdown { accepted: true }) = read {
                if let Some(ending) = service.ending() {
                    let _ = outbox.send(Outgoing::Stopping(ending));
                }
            }
            drop(outbox);
            read.map(drop)
        },
        write_messages(MessageWriter::new(writer), inbox, closing.subscribe()),
    );
    // After a failed write, calls may still be running; their answers go
    // nowhere, but they finish.
    while calls.join_next().await.is_some() {}
    read.and(write)
}

/// Why a connection stopped reading, when the framing did not break.
enum Stopped {
    /// The peer stopped sending, or the writer is gone.
    Left,
    /// `shutdown` resolved; `accepted` says whether the connection's hello
    /// was, so that the client is told how the daemon ends.
    Shutdown { accepted: bool },
}

/// Reads requests and routes each one until the peer stops sending,
/// `shutdown` resolves, the writer is gone, or the framing breaks.
async fn read_requests<R, Svc>(
    mut reader: MessageReader<R>,
    info: &DaemonInfo,
    service: Arc<Svc>,
    outbox: &Outbox,
    shutdown: impl Future<Output = ()>,
    calls: &mut JoinSet<()>,
    forwarders: &Arc<Forwarders>,
) -> Result<Stopped, FrameError>
where
    R: AsyncRead + Unpin,
    Svc: Service + 'static,
{
    let mut shutdown = std::pin::pin!(shutdown);
    let mut connection = Connection::AwaitingHello;
    // Tells the service its client left, however this stops reading.
    let mut accepted = None;
    loop {
        // `read_line` is not cancel-safe, so only branches that end the
        // connection may race it.
        let line = tokio::select! {
            biased;
            () = &mut shutdown => {
                return Ok(Stopped::Shutdown {
                    accepted: accepted.is_some(),
                });
            }
            // The writer stops early only when a write failed.
            () = outbox.closed() => return Ok(Stopped::Left),
            line = reader.read_line() => line,
        };
        let line = match line {
            Ok(Some(line)) => line,
            Ok(None) => return Ok(Stopped::Left),
            Err(error @ FrameError::LineTooLong { .. }) => {
                // Best effort: tell the peer why the connection is closing.
                let _ = outbox.send(Outgoing::Response(Response {
                    id: None,
                    outcome: Err(RpcError::new(ErrorCode::InvalidRequest, error.to_string())),
                }));
                return Err(error);
            }
            Err(error @ (FrameError::Io(_) | FrameError::Stalled { .. })) => return Err(error),
        };
        let response = match Message::parse(&line) {
            Ok(Message::Request(Request { id, method, params })) => {
                match connection.route(&method, params, info, &*service) {
                    Ok(Route::Hello { response, client }) => {
                        service.hello(&client);
                        // A connection's hello is accepted once.
                        let _ = accepted.insert(Accepted(Arc::clone(&service)));
                        Response {
                            id: Some(id),
                            outcome: Ok(response),
                        }
                    }
                    Ok(Route::Call(call)) => {
                        let responder = Responder::new(id, outbox);
                        let service = Arc::clone(&service);
                        let forwarders = Arc::clone(forwarders);
                        calls.spawn(async move {
                            let session = call.session().cloned();
                            let answer = call.run(&*service).await;
                            // What the session published before answering,
                            // such as a refused turn's end, comes first.
                            if let Some(session) = session {
                                forwarders.flush(&session).await;
                            }
                            responder.send(answer);
                        });
                        // A finished call stays in the set until joined.
                        while calls.try_join_next().is_some() {}
                        continue;
                    }
                    Ok(Route::Attach(request)) => {
                        let responder = Responder::new(id, outbox);
                        let service = Arc::clone(&service);
                        let forwarders = Arc::clone(forwarders);
                        calls.spawn(async move {
                            attach(&*service, request, responder, &forwarders).await;
                        });
                        while calls.try_join_next().is_some() {}
                        continue;
                    }
                    Ok(Route::Login(params)) => {
                        let responder = Responder::new(id, outbox);
                        let service = Arc::clone(&service);
                        let forwarders = Arc::clone(forwarders);
                        calls.spawn(async move {
                            login(&*service, params, responder, &forwarders).await;
                        });
                        while calls.try_join_next().is_some() {}
                        continue;
                    }
                    Ok(Route::Watch(request)) => {
                        let responder = Responder::new(id, outbox);
                        let service = Arc::clone(&service);
                        let forwarders = Arc::clone(forwarders);
                        calls.spawn(async move {
                            server_settings::watch(&*service, request, responder, &forwarders)
                                .await;
                        });
                        while calls.try_join_next().is_some() {}
                        continue;
                    }
                    Ok(Route::Detach(SessionDetachParams { session })) => {
                        forwarders.detach(&session);
                        Response {
                            id: Some(id),
                            outcome: encode_result::<SessionDetach>(&SessionDetachResponse {}),
                        }
                    }
                    Err(error) => Response {
                        id: Some(id),
                        outcome: Err(error),
                    },
                }
            }
            // Clients send no notifications and the daemon sends no
            // requests, so neither needs a reply.
            Ok(Message::Notification(_) | Message::Response(_)) => continue,
            Err(error) => error.to_response(),
        };
        // A send fails only once the writer is gone, which the next
        // iteration observes.
        let _ = outbox.send(Outgoing::Response(response));
    }
}

/// Writes queued messages in order until every sender is gone or a write
/// fails, or, once `closing` is set, a write does not finish within
/// [`CLOSE_GRACE`]. Returning drops `inbox`, which tells the reader to stop.
async fn write_messages<W: AsyncWrite + Unpin>(
    mut writer: MessageWriter<W>,
    mut inbox: mpsc::UnboundedReceiver<Outgoing>,
    closing: watch::Receiver<bool>,
) -> Result<(), FrameError> {
    while let Some(outgoing) = inbox.recv().await {
        // The permit returns to the queue once the line is written.
        let (message, _permit) = match outgoing {
            Outgoing::Response(response) => (Message::Response(response), None),
            Outgoing::Notification(notification, permit) => {
                (Message::Notification(notification), Some(permit))
            }
            Outgoing::Stopping(ending) => {
                let params = DaemonStoppingParams::new(ending);
                let notice = notification::<DaemonStoppingNotification>(&params)
                    .expect("a stopping notice holds only JSON data");
                (Message::Notification(notice), None)
            }
        };
        let mut closing = closing.clone();
        let stalled = async {
            // The sender outlives the writer, so this only waits.
            let _ = closing.wait_for(|closing| *closing).await;
            tokio::time::sleep(CLOSE_GRACE).await;
        };
        tokio::select! {
            written = writer.write(&message) => written?,
            () = stalled => return Err(FrameError::Stalled { grace: CLOSE_GRACE }),
        }
    }
    Ok(())
}

/// A connection whose hello the service heard, which hears that it left
/// once this drops.
struct Accepted<Svc: Service>(Arc<Svc>);

impl<Svc: Service> Drop for Accepted<Svc> {
    fn drop(&mut self) {
        self.0.left();
    }
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
