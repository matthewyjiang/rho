//! The daemon's answers to the protocol: [`Service`], one method per
//! protocol method, which [`crate::serve_connection`] calls for each
//! request a connection reads.

use std::{collections::BTreeSet, future::Future};

use crate::methods::*;
use crate::{
    forward::JobWatch,
    login_relay::LoginStream,
    server_codec::unsupported,
    server_host::{HostService, NoHost},
    server_session_order::SessionOrder,
    server_settings::SettingsService,
    subscription::Subscription,
    BrowserFrames, BuildId, CompressionHooks, ConnectionId, ProtocolVersion, RestartCost, RpcError,
};

/// The daemon's answers to post-handshake requests, one method per protocol
/// method.
///
/// [`crate::serve_connection`] owns the protocol: framing, the hello gate,
/// version checks, params decoding, and concurrency. Implementors supply
/// only daemon behavior.
///
/// Calls overlap within and across connections, save those
/// [`Self::session_order`] lines up, so implementors synchronize their own
/// state. A call should resolve once its answer is known: a connection waits
/// for its calls before it closes, even at shutdown, so work that outlives a
/// request belongs in a task the implementor owns.
///
/// A fallible method's error is sent to the client as is; use the
/// [`crate::ErrorCode`] that names the failure.
///
/// Every fallible method, and every [`SettingsService`] method, answers
/// [`crate::ErrorCode::MethodNotFound`] unless overridden, so a daemon that serves
/// part of the protocol, such as a test double, implements only what it
/// serves. The handshake hooks, status, stop, restart, and the job list
/// cannot fail, so every implementor answers them.
///
/// NEXT_MAJOR(rho-protocol Service): split Service into supertraits and accessors by feature group.
/// Until then this file, the trait alone, keeps a legacy line budget
/// (`scripts/architecture.json`).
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

    /// Called as [`Self::left`] is, with the connection that left, which
    /// may have taken a session's browser over with
    /// [`Self::control_browser_from`]. Calls [`Self::left`] unless
    /// overridden; an override should call it too.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): pass the connection to `left` and remove `left_connection`.
    ///
    /// A new parameter on `left` would break every implementor, so this
    /// method carries the connection until the next major.
    fn left_connection(&self, connection: ConnectionId) {
        let _ = connection;
        self.left();
    }

    /// Called when the handshake refuses a client newer than the daemon,
    /// which speaks `client`. Returns what restarting the daemon would cost
    /// now, which the refusal carries ([`crate::VersionMismatch::restart`]). That
    /// client may replace a daemon whose restart is free, so never report
    /// less than there is. The refused connection was never accepted, so it
    /// is not one of the clients a restart disconnects. It runs in the
    /// connection's read loop, so it must return without waiting.
    fn refused_newer(&self, client: ProtocolVersion) -> RestartCost;

    /// Called when the handshake accepts `client`, whose hello names
    /// `build`, another build than the daemon's ([`crate::DaemonInfo::build`]).
    /// Returns what restarting the daemon would cost now, which the answer
    /// carries ([`crate::HelloResponse::skew`]). It is called before
    /// [`Self::hello`], so that client is not one of the clients a restart
    /// disconnects. It runs in the connection's read loop, so it must
    /// return without waiting.
    fn skewed(&self, client: &ClientInfo, build: &BuildId) -> RestartCost;

    /// What the service does that a daemon of an earlier release may not,
    /// which every hello's answer names
    /// ([`crate::HelloAnswer::features`]). None by default. It runs in the
    /// connection's read loop, so it must return without waiting.
    fn features(&self) -> BTreeSet<DaemonFeature> {
        BTreeSet::new()
    }

    /// Which daemon this is, which every hello's and status's answer names
    /// ([`crate::HelloAnswer::identity`]); `None`, the default, names none.
    /// It runs in the connection's read loop, so it must return without waiting.
    fn identity(&self) -> Option<DaemonIdentity> {
        None
    }

    /// How the daemon ends, which each connection whose hello was accepted
    /// tells its client in [`crate::methods::DAEMON_STOPPING`] once the
    /// `shutdown` future passed to [`crate::serve_connection`] closed it; called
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
    /// NEXT_MAJOR(rho-protocol): add clients and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
    fn answer_status(&self) -> impl Future<Output = DaemonStatusAnswer> + Send {
        async move {
            DaemonStatusAnswer::new(self.status().await, /*clients*/ None)
        }
    }

    /// Handles `rho/daemon/stop`: begin a graceful shutdown, typically by
    /// resolving the `shutdown` future passed to [`crate::serve_connection`]. The
    /// acknowledgement is written once this resolves, and that shutdown does
    /// not cancel it.
    fn stop(&self) -> impl Future<Output = ()> + Send;

    /// Handles `rho/daemon/restart`: begin re-executing the daemon in place,
    /// which, like a stop, resolves the `shutdown` future passed to
    /// [`crate::serve_connection`]. The acknowledgement is written once this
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

    /// Handles `rho/session/new` as [`Self::new_session`] does, on the
    /// runtime the query names ([`SessionNewQuery::runtime`]). By default,
    /// [`Self::new_session`] for a query that names none, or rho's own
    /// loop, and [`crate::ErrorCode::InvalidParams`] for one that names
    /// another runtime, which such a service does not run.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add runtime to SessionNewParams and remove SessionNewQuery, SessionNewQueried and Service::new_session_query.
    fn new_session_query(
        &self,
        query: SessionNewQuery,
    ) -> impl Future<Output = Result<SessionNewResponse, RpcError>> + Send {
        async move {
            match query.runtime {
                None | Some(crate::AgentRuntime::Rho) => self.new_session(query.params).await,
                Some(_) => Err(RpcError::new(
                    crate::ErrorCode::InvalidParams,
                    "this daemon runs sessions on rho's own loop alone",
                )),
            }
        }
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

    /// Handles `rho/session/prompt` as [`Self::answer_prompt`] does, sent by
    /// the session the query names ([`SessionPromptQuery::from`]). By
    /// default, [`Self::answer_prompt`] with the params alone, so the
    /// prompt's message reads as the person's. A service that marks who
    /// sent it names [`DaemonFeature::MessageOrigins`] in [`Self::features`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): fold SessionPromptQuery::from into PromptAuthor as Session { id } and remove SessionPromptQuery, SessionPromptQueried and Service::answer_prompt_query.
    fn answer_prompt_query(
        &self,
        query: SessionPromptQuery,
    ) -> impl Future<Output = Result<SessionPromptAnswer, RpcError>> + Send {
        self.answer_prompt(query.params)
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

    /// Handles `rho/session/cancel` with the full query. By default, refuses
    /// one that names its turn ([`SessionCancelQuery::turn`]) with
    /// [`crate::ErrorCode::InvalidParams`] rather than stop another, and
    /// otherwise calls [`Self::cancel_session`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add turn to SessionCancelParams and remove SessionCancelQuery, SessionCancelQueried and Service::cancel_session_query.
    fn cancel_session_query(
        &self,
        query: SessionCancelQuery,
    ) -> impl Future<Output = Result<SessionCancelResponse, RpcError>> + Send {
        async move { self.cancel_session(query.unguarded()?).await }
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

    /// Handles `rho/session/steer` with the full query. By default, refuses
    /// attachments and [`SessionSteerQuery::expected_turn`] with
    /// [`crate::ErrorCode::InvalidParams`] rather than silently dropping
    /// either. Otherwise calls [`Self::steer_session`], ignoring
    /// [`SessionSteerQuery::from`] and
    /// [`SessionSteerQuery::idempotency_key`]. A service that takes
    /// attachments names [`DaemonFeature::SteerAttachments`] in [`Self::features`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): replace SessionSteerParams::text with content: Vec<ContentBlock>, as a prompt carries, add from, idempotency_key and expected_turn to SessionSteerParams, and remove SessionSteerQuery, SessionSteerQueried and Service::steer_session_query.
    fn steer_session_query(
        &self,
        query: SessionSteerQuery,
    ) -> impl Future<Output = Result<SessionSteerResponse, RpcError>> + Send {
        async move { self.steer_session(query.text_alone()?).await }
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

    /// Handles `rho/session/answer` as [`Self::answer_session`] does, with
    /// the push's fingerprint ([`SessionAnswerQuery::fingerprint`]). By
    /// default, [`Self::answer_session`] for an answer that carries none,
    /// and [`crate::ErrorCode::InvalidParams`] for one that does, so a
    /// service that does not check it never takes such an answer
    /// unchecked. A service that checks it names
    /// [`DaemonFeature::AnswerFingerprints`] in [`Self::features`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add fingerprint to SessionAnswerParams and remove SessionAnswerQuery, SessionAnswerQueried and Service::answer_session_query.
    fn answer_session_query(
        &self,
        query: SessionAnswerQuery,
    ) -> impl Future<Output = Result<SessionAnswerResponse, RpcError>> + Send {
        async move { self.answer_session(query.params_alone()?).await }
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

    /// Handles `rho/session/answer_question_by_agent`: hand a question's
    /// answer from an agent outside any session to whoever asked, if the
    /// request is an open question anyone but the user may answer.
    fn answer_question_by_agent(
        &self,
        params: SessionAnswerQuestionByAgentParams,
    ) -> impl Future<Output = Result<SessionAnswerQuestionByAgentResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_ANSWER_QUESTION_BY_AGENT)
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

    /// Handles `rho/session/configure`: apply one change, immediately
    /// for child defaults, otherwise between turns. Return current options.
    fn configure_session(
        &self,
        params: SessionConfigureParams,
    ) -> impl Future<Output = Result<SessionConfigureResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_CONFIGURE)
    }

    /// Handles `rho/session/mcp` unless [`Self::answer_session_mcp`] is
    /// overridden: read the loaded session's MCP inventory without waiting
    /// for a turn.
    fn session_mcp(
        &self,
        params: SessionMcpParams,
    ) -> impl Future<Output = Result<SessionMcpInventory, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_MCP)
    }

    /// Handles `rho/session/mcp` as [`Self::session_mcp`] does, also saying
    /// which stored secrets each server waits for
    /// ([`SessionMcpInventoryAnswer`]). By default, the answer of
    /// [`Self::session_mcp`], which says of none.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add missing_secrets to SessionMcpServer and remove SessionMcpInventoryAnswer, SessionMcpServerAnswer, SessionMcpReloadAnswer, SessionMcpAnswered, SessionMcpReloadAnswered, Service::answer_session_mcp and Service::answer_session_mcp_reload.
    fn answer_session_mcp(
        &self,
        params: SessionMcpParams,
    ) -> impl Future<Output = Result<SessionMcpInventoryAnswer, RpcError>> + Send {
        async move { Ok(self.session_mcp(params).await?.into()) }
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

    /// Handles `rho/session/mcp/reload` unless
    /// [`Self::answer_session_mcp_reload`] is overridden: reconcile the
    /// loaded session's MCP servers with the config as it is now, between
    /// its turns.
    fn session_mcp_reload(
        &self,
        params: SessionMcpReloadParams,
    ) -> impl Future<Output = Result<SessionMcpReloadResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_MCP_RELOAD)
    }

    /// Handles `rho/session/mcp/reload` as [`Self::session_mcp_reload`]
    /// does, its inventory also saying which stored secrets each server
    /// waits for ([`SessionMcpReloadAnswer`]). By default, the answer of
    /// [`Self::session_mcp_reload`], which says of none.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add missing_secrets to SessionMcpServer and remove SessionMcpInventoryAnswer, SessionMcpServerAnswer, SessionMcpReloadAnswer, SessionMcpAnswered, SessionMcpReloadAnswered, Service::answer_session_mcp and Service::answer_session_mcp_reload.
    fn answer_session_mcp_reload(
        &self,
        params: SessionMcpReloadParams,
    ) -> impl Future<Output = Result<SessionMcpReloadAnswer, RpcError>> + Send {
        async move { Ok(self.session_mcp_reload(params).await?.into()) }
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

    /// Handles `rho/session/background/ended`: list the background work a
    /// session ran that has ended.
    fn session_background_ended(
        &self,
        params: SessionBackgroundEndedParams,
    ) -> impl Future<Output = Result<SessionBackgroundEndedResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_BACKGROUND_ENDED)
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

    /// Handles `rho/session/tree`: list the session's conversation tree
    /// and its turns' workspace checkpoints, leaving those out while a turn
    /// runs and for a session not loaded, which it reads without loading it.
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

    /// Handles `rho/session/commands/refresh`: list the loaded session's
    /// commands again from their files, without waiting for its turn.
    fn refresh_session_commands(
        &self,
        params: SessionCommandsRefreshParams,
    ) -> impl Future<Output = Result<SessionCommandsRefreshResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_COMMANDS_REFRESH)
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

    /// Handles `rho/session/attach` as [`Self::attach_session`] does, also
    /// reading the query's entry cursor, window and tool output deferral and
    /// saying how the replay used them ([`SessionAttachAnswer`]). By
    /// default, [`Self::attach_session`] of the query's params, which
    /// ignores them; a service that overrides it names
    /// [`DaemonFeature::EntryCursors`], [`DaemonFeature::ReplayWindows`] or
    /// [`DaemonFeature::DeferredToolOutput`], for what it reads, in
    /// [`Self::features`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add after_entry, window and defer_tool_output to SessionAttachParams and SessionObserveParams, and resumed_after and earlier to SessionAttachResponse, and remove SessionAttachQuery, SessionObserveQuery, SessionAttachAnswer, SessionAttachQueried, SessionObserveQueried, Service::attach_session_query and Service::observe_session_query.
    fn attach_session_query(
        &self,
        query: SessionAttachQuery,
    ) -> impl Future<Output = Result<(SessionAttachAnswer, Subscription), RpcError>> + Send {
        async move {
            let (response, subscription) = self.attach_session(query.params).await?;
            Ok((SessionAttachAnswer::new(response), subscription))
        }
    }

    /// Handles `rho/session/observe` as [`Self::observe_session`] does, as
    /// [`Self::attach_session_query`] does for an attach.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add after_entry, window and defer_tool_output to SessionAttachParams and SessionObserveParams, and resumed_after and earlier to SessionAttachResponse, and remove SessionAttachQuery, SessionObserveQuery, SessionAttachAnswer, SessionAttachQueried, SessionObserveQueried, Service::attach_session_query and Service::observe_session_query.
    fn observe_session_query(
        &self,
        query: SessionObserveQuery,
    ) -> impl Future<Output = Result<(SessionAttachAnswer, Subscription), RpcError>> + Send {
        async move {
            let (response, subscription) = self.observe_session(query.params).await?;
            Ok((SessionAttachAnswer::new(response), subscription))
        }
    }

    /// Answers `rho/session/history`: a page of the session's saved
    /// conversation through an entry. A service that serves it names
    /// [`DaemonFeature::ReplayWindows`] in [`Self::features`].
    fn session_history(
        &self,
        params: SessionHistoryParams,
    ) -> impl Future<Output = Result<SessionHistoryResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_HISTORY)
    }

    /// Answers `rho/session/tool_output`: deferred tool output items by ref. A
    /// service that serves it, and defers tool output where a query asks,
    /// names [`DaemonFeature::DeferredToolOutput`] in [`Self::features`].
    fn session_tool_output(
        &self,
        params: SessionToolOutputParams,
    ) -> impl Future<Output = Result<SessionToolOutputResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_TOOL_OUTPUT)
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

    /// Answers `rho/session/owned`: a page of the saved sessions one
    /// session owns, which [`Self::list_sessions`] leaves out.
    fn list_owned_sessions(
        &self,
        params: SessionOwnedParams,
    ) -> impl Future<Output = Result<SessionOwnedResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_OWNED)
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

    /// Handles `rho/session/seen`: a person saw the session. A service that
    /// serves it names [`DaemonFeature::SessionSeen`] in [`Self::features`].
    fn see_session(
        &self,
        params: SessionSeenParams,
    ) -> impl Future<Output = Result<SessionSeenResponse, RpcError>> + Send {
        let _ = params;
        unsupported(SESSION_SEEN)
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

    /// Answers a `rho/job/list` that follows the list: every job, published
    /// whole again each time one changes. The connection answers with the
    /// current list, then sends what changed as `rho/job/changed` until it
    /// lists with `follow` again or ends. `None`, the default, answers
    /// with [`Self::list_jobs`] once; a service that returns a watch names
    /// [`DaemonFeature::JobChanges`] in [`Self::features`].
    fn watch_jobs(&self) -> impl Future<Output = Option<JobWatch>> + Send {
        std::future::ready(None)
    }

    /// Handles `rho/worktree/prune`: remove the session worktrees that are
    /// safe to remove, or with `dry_run` only say which, and report each.
    fn prune_worktrees(
        &self,
        params: WorktreePruneParams,
    ) -> impl Future<Output = Result<WorktreePruneResponse, RpcError>> + Send {
        let _ = params;
        unsupported(WORKTREE_PRUNE)
    }

    /// Handles `rho/runtime/list`: the runtimes a session may run on, each
    /// with why this machine cannot run it, if it cannot.
    fn list_runtimes(
        &self,
        params: RuntimeListParams,
    ) -> impl Future<Output = Result<RuntimeListResponse, RpcError>> + Send {
        let _ = params;
        unsupported(RUNTIME_LIST)
    }

    /// Answers `rho/provider/list`: the providers a setup screen offers,
    /// popular first, each with how to sign in to it.
    fn list_providers(
        &self,
        params: ProviderListParams,
    ) -> impl Future<Output = Result<ProviderListResponse, RpcError>> + Send {
        let _ = params;
        unsupported(PROVIDER_LIST)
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

    /// Handles `rho/browser/watch`: start a screencast of the tab, which
    /// sends its frames, as the client's `rho/browser/frame_ack`s allow,
    /// and its cursors, unacked, through the [`crate::BrowserFrameSender`]
    /// whose [`BrowserFrames`] this returns (see [`crate::browser_frames()`]).
    /// The connection sends the response, then forwards them until the
    /// sender is gone or the connection ends, when it drops the stream: the
    /// watch's client left, so the service should stop the screencast.
    fn watch_browser(
        &self,
        params: BrowserWatchParams,
    ) -> impl Future<Output = Result<(BrowserWatchResponse, BrowserFrames), RpcError>> + Send {
        let _ = params;
        unsupported(BROWSER_WATCH)
    }

    /// Handles `rho/browser/frame_ack`: let the watch send its next frame.
    fn ack_browser_frame(
        &self,
        params: BrowserFrameAckParams,
    ) -> impl Future<Output = Result<BrowserFrameAckResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BROWSER_FRAME_ACK)
    }

    /// Handles `rho/browser/unwatch`: stop the watch's screencast and drop
    /// its sender, which ends the connection's forwarding.
    fn unwatch_browser(
        &self,
        params: BrowserUnwatchParams,
    ) -> impl Future<Output = Result<BrowserUnwatchResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BROWSER_UNWATCH)
    }

    /// Handles `rho/browser/input`: send a person's input to the tab. The
    /// connection calls this, `navigate_browser`, `browser_tab`,
    /// `control_browser`, `browser_viewport` and `close_browser` one at a
    /// time for each of its clients, in the order the client sent them, so
    /// an answer resolves only once the input was dispatched; calls of
    /// other connections may run meanwhile.
    fn browser_input(
        &self,
        params: BrowserInputParams,
    ) -> impl Future<Output = Result<BrowserInputResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BROWSER_INPUT)
    }

    /// Handles `rho/browser/navigate`: load a URL in the tab, or step
    /// through its history.
    fn navigate_browser(
        &self,
        params: BrowserNavigateParams,
    ) -> impl Future<Output = Result<BrowserNavigateResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BROWSER_NAVIGATE)
    }

    /// Handles `rho/browser/tab`: open, close or switch to a tab.
    fn browser_tab(
        &self,
        params: BrowserTabParams,
    ) -> impl Future<Output = Result<BrowserTabResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BROWSER_TAB)
    }

    /// Handles `rho/browser/control` as [`Self::control_browser`] does,
    /// from `connection`: a browser a person took over goes back to the
    /// agent once the connection that took it leaves
    /// ([`Self::left_connection`]). Calls [`Self::control_browser`] unless
    /// overridden. The connection calls this, not that.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): pass the connection to `control_browser` and remove `control_browser_from`.
    ///
    /// A new parameter on `control_browser` would break every implementor,
    /// so this method carries the connection until the next major.
    fn control_browser_from(
        &self,
        connection: ConnectionId,
        params: BrowserControlParams,
    ) -> impl Future<Output = Result<BrowserControlResponse, RpcError>> + Send {
        let _ = connection;
        self.control_browser(params)
    }

    /// Handles `rho/browser/control`: hand the browser to a person or back
    /// to the agent.
    fn control_browser(
        &self,
        params: BrowserControlParams,
    ) -> impl Future<Output = Result<BrowserControlResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BROWSER_CONTROL)
    }

    /// Handles `rho/browser/viewport`: render the session's tabs at the
    /// viewport the client a person drives from reports, as
    /// [`BrowserViewportParams::clamp`] clamps it, answering the one
    /// applied. Any connection's request applies, the last one winning, so
    /// it takes none. The connection runs it in order with
    /// `browser_input` and the rest.
    fn browser_viewport(
        &self,
        params: BrowserViewportParams,
    ) -> impl Future<Output = Result<BrowserViewportResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BROWSER_VIEWPORT)
    }

    /// Handles `rho/browser/close`: close the session's browser context.
    fn close_browser(
        &self,
        params: BrowserCloseParams,
    ) -> impl Future<Output = Result<BrowserCloseResponse, RpcError>> + Send {
        let _ = params;
        unsupported(BROWSER_CLOSE)
    }

    /// What answers host calls, which work on the daemon's machine for a
    /// person's frontend, such as `rho/host/info`. A service that works on
    /// no machine keeps this, which answers each with
    /// [`crate::ErrorCode::MethodNotFound`]. An accessor, not a supertrait
    /// as [`SettingsService`] is, so implementors outside this crate build
    /// unchanged.
    fn host(&self) -> &impl HostService {
        &NoHost
    }

    /// What hears of the compression clients ask for; an accessor, as [`Self::host`] is.
    fn compression(&self) -> &impl CompressionHooks {
        &()
    }

    /// What lines up the calls that take a session in turn
    /// ([`SessionOrder`]); an accessor, as [`Self::host`] is.
    fn session_order(&self) -> &impl SessionOrder {
        &()
    }
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
