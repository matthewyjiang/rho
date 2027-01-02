//! Establishing, maintaining, and closing one MCP server session.
//!
//! Everything here is per-server. Startup is bounded so a broken server cannot
//! stall a session; after the handshake succeeds a maintenance task owns the
//! long-lived server-to-client traffic (tool-list changes, keepalive) so the
//! tool call path stays a plain request/response.

// `logging/setLevel` carries a SEP-2577 deprecation marker in rmcp while every
// shipping server still uses it.
#![expect(deprecated)]

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
};

use anyhow::{bail, Context};
use rho_other_agents::executable::search_folders;
use rho_sdk::Workspace;
use rmcp::{
    model::{LoggingLevel, SetLevelRequestParams},
    service::{PeerRequestOptions, RunningService},
    transport::{
        streamable_http_client::StreamableHttpClientTransportConfig, StreamableHttpClientTransport,
        TokioChildProcess,
    },
    Peer, RoleClient, ServiceExt,
};

use super::{
    catalog::{self, McpCatalogHandle},
    client::{McpClientHandler, McpClientServices, McpEventReceiver, McpServerEvent},
    definition::McpToolDefinition,
    elicitation::{McpElicitationService, McpElicitationSupport},
    http_client::McpTransportClient,
    inflight::McpInFlightCalls,
    oauth::{self, McpHttpClient, McpLoginRequired, Prepared},
    progress::McpProgressRouter,
    report::McpLiveServerState,
    secrets::StoredSecrets,
    stdio_watch::McpStdio,
    tool::McpToolSlot,
    McpSessionOptions,
};
use crate::caller_context::SESSION_ID_ENV;
use crate::config::mcp::validate;
use crate::config::mcp::{McpLogLevel, McpServerConfig, McpToolFilter, McpTransport};
use rho_other_agents::ambient::Ambient;

mod access;

pub use access::begin_login;
use access::{resolve_headers, resolve_http_client, stored_secrets};

pub(super) type McpSession = RunningService<RoleClient, McpClientHandler>;

// The local end-to-end fixture initializes in about 40 ms. Two minutes leaves
// a 3,000x margin for cold package runners while still bounding broken servers.
pub(super) const MCP_SERVER_STARTUP_BUDGET: std::time::Duration =
    std::time::Duration::from_secs(120);
// Graceful MCP session teardown should be quick; bound it so one hung server
// cannot stall process or CLI shutdown.
const MCP_SESSION_CLOSE_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
// Remote sessions can be dropped by an idle proxy without any local signal, so
// they are pinged. A stdio child's death is observable directly and needs none.
const MCP_KEEPALIVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);
// One task owns all of a session's maintenance, so a server that accepts a
// request and never answers would stop every later tool-list change and
// reachability update. Bound each request well inside the keepalive interval so
// the next tick still gets its turn.
const MCP_MAINTENANCE_REQUEST_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

pub(super) enum ConnectResult {
    Ready(Box<ConnectedServer>),
    /// Secrets the server reads are not stored, so it was not started.
    NeedsSecrets {
        missing: Vec<rho_protocol::McpSecretSlot>,
    },
    /// It signs in with OAuth and no stored tokens let it connect, so it
    /// was not started; only a person's sign-in fixes it.
    NeedsLogin {
        error: McpLoginRequired,
    },
    Failed {
        error: anyhow::Error,
    },
    TimedOut,
}

/// A server that finished its handshake and first discovery.
pub(super) struct ConnectedServer {
    pub(super) session: McpSession,
    pub(super) discovered: McpToolDiscovery,
    /// `initialize` guidance, passed to the model as server-authored context.
    pub(super) instructions: Option<String>,
    pub(super) progress: McpProgressRouter,
    /// The registry this server's tools publish themselves in, so server
    /// requests can be routed back to the call that caused them.
    pub(super) calls: McpInFlightCalls,
    pub(super) events: McpEventReceiver,
    pub(super) offers: McpServerOffers,
    /// What it started from, which a reload compares with what it would
    /// start from now.
    pub(super) launch: McpLaunch,
}

/// Everything a server's start reads: its config, the variables its
/// `env_from_env` and `headers_from_env` name as the session's environment
/// held them, the `PATH` a stdio command is looked up on, and its stored
/// secrets. A reload keeps a running server only while all of it is
/// unchanged, so a changed config, variable, executable, or secret reaches
/// the server. Not `Debug`: it holds secret values.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct McpLaunch {
    server: McpServerConfig,
    variables: BTreeMap<String, Option<String>>,
    path: Option<std::ffi::OsString>,
    secrets: BTreeMap<String, String>,
}

impl McpLaunch {
    fn of(
        server: &McpServerConfig,
        environment: &Ambient,
        secrets: BTreeMap<String, String>,
    ) -> Self {
        let path = match &server.transport {
            McpTransport::Stdio { .. } => environment.path(),
            McpTransport::StreamableHttp { .. } => None,
        };
        Self {
            server: server.as_started(),
            variables: server
                .transport
                .variables_read()
                .values()
                .map(|variable| (variable.clone(), environment.read(variable)))
                .collect(),
            path,
            secrets,
        }
    }

    /// What `server` would start from now under `options`. An error, such
    /// as a credential store that fails or does not answer within the
    /// startup budget, means it cannot be known; a reload then keeps the
    /// running server, since a restart would fail the same way.
    pub(super) async fn now(
        identity: &str,
        server: &McpServerConfig,
        options: &McpSessionOptions,
    ) -> anyhow::Result<Self> {
        let secrets =
            match stored_secrets(options, identity, server.transport.secret_names()).await? {
                StoredSecrets::Ready(values) => values,
                // Its start would differ: it would not start at all.
                StoredSecrets::Missing(_) => BTreeMap::new(),
            };
        Ok(Self::of(server, &options.environment.current(), secrets))
    }
}

/// Selected, validated definitions and the tools excluded by configuration.
#[derive(Debug, Default)]
pub(super) struct McpToolDiscovery {
    pub(super) definitions: Vec<(String, McpToolDefinition)>,
    pub(super) filtered_out_count: usize,
}

#[derive(Debug, thiserror::Error)]
enum ToolDiscoveryError {
    #[error("MCP tool discovery exceeded its deadline")]
    TimedOut,
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// What the host is able to serve a server beyond `roots/list`.
///
/// Passed in from the session plan because it is a property of the run, not of
/// the server: an inventory pass has no turn to interrupt and no model bound.
#[derive(Clone, Debug)]
pub(super) struct McpSessionServices {
    pub(super) elicitation: McpElicitationSupport,
}

/// Which optional primitives a server declared at `initialize`.
///
/// Rho only asks for what a server said it has. Listing prompts on a server
/// that declares none is a guaranteed error and a wasted round-trip in the
/// startup budget, and the same holds for argument completion, which is asked
/// for while someone is still typing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct McpServerOffers {
    pub(super) prompts: bool,
    pub(super) resources: bool,
    pub(super) completions: bool,
}

impl McpServerOffers {
    fn from_session(session: &McpSession) -> Self {
        session
            .peer_info()
            .map(|info| Self::from_capabilities(&info.capabilities))
            .unwrap_or_default()
    }

    /// Read straight from the declared capabilities, so the mapping can be
    /// checked without standing up a session.
    fn from_capabilities(capabilities: &rmcp::model::ServerCapabilities) -> Self {
        Self {
            prompts: capabilities.prompts.is_some(),
            resources: capabilities.resources.is_some(),
            completions: capabilities.completions.is_some(),
        }
    }
}

/// A stdio server's program could not be started: not found on the
/// session's `PATH`, or refused by the operating system. Its `Display` is
/// the outermost reason, as session reports show it.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(super) struct McpStdioStartFailed(anyhow::Error);

impl McpStdioStartFailed {
    /// The reason with each cause behind it.
    pub(super) fn detail(&self) -> String {
        format!("{:#}", self.0)
    }
}

/// Establish and discover under one startup budget, with the server started in,
/// and its headers read from, the environment of `options` (#1659), and a
/// stdio server's process run as `stdio` says. After the session exists,
/// failures and timeouts always attempt a bounded close instead of relying
/// on Drop alone.
pub(super) async fn connect_server_bounded(
    identity: &str,
    server: &McpServerConfig,
    options: &McpSessionOptions,
    stdio: &McpStdio,
) -> ConnectResult {
    let environment = &options.environment.current();
    // A server missing a stored secret would fail anyway, as a less telling
    // error, so it is not started.
    let secrets = match stored_secrets(options, identity, server.transport.secret_names()).await {
        Ok(StoredSecrets::Ready(values)) => values,
        Ok(StoredSecrets::Missing(names)) => {
            let kind = match &server.transport {
                McpTransport::Stdio { .. } => rho_protocol::McpSecretKind::Env,
                McpTransport::StreamableHttp { .. } => rho_protocol::McpSecretKind::Header,
            };
            return ConnectResult::NeedsSecrets {
                missing: names
                    .into_iter()
                    .map(|name| rho_protocol::McpSecretSlot::new(kind, name))
                    .collect(),
            };
        }
        Err(error) => return ConnectResult::Failed { error },
    };
    let launch = McpLaunch::of(server, environment, secrets.clone());
    let authorizing = resolve_http_client(
        identity,
        server,
        options.authorization,
        environment,
        &secrets,
        options.oauth_tokens(),
    );
    // A browser login is a person's pace, not a server's, so it runs before
    // the startup clock, under its own budgets. Everything else authorizing
    // does, a server's check for OAuth included, counts inside it.
    let waits_for_a_person = matches!(
        &server.transport,
        McpTransport::StreamableHttp { oauth: setting, .. }
            if oauth::may_wait_for_a_person(setting, options.authorization)
    );
    let (prepared, deadline) = if waits_for_a_person {
        let prepared = authorizing.await;
        (
            prepared,
            tokio::time::Instant::now() + MCP_SERVER_STARTUP_BUDGET,
        )
    } else {
        let deadline = tokio::time::Instant::now() + MCP_SERVER_STARTUP_BUDGET;
        match tokio::time::timeout_at(deadline, authorizing).await {
            Ok(prepared) => (prepared, deadline),
            Err(_) => return ConnectResult::TimedOut,
        }
    };
    let http_client = match prepared {
        Ok(Prepared::Client(http_client)) => http_client,
        Ok(Prepared::NeedsLogin(error)) => return ConnectResult::NeedsLogin { error },
        Err(error) => return ConnectResult::Failed { error },
    };

    let progress = McpProgressRouter::new();
    let calls = McpInFlightCalls::new();
    let (event_sender, events) = tokio::sync::mpsc::unbounded_channel();
    let handler = McpClientHandler::new(
        identity,
        options.roots.clone(),
        progress.clone(),
        event_sender,
        McpClientServices {
            elicit: McpElicitationService::new(
                identity,
                calls.clone(),
                options.services.elicitation,
            ),
        },
    );
    let session = match tokio::time::timeout_at(
        deadline,
        establish_session(
            identity,
            server,
            handler,
            http_client,
            environment,
            &secrets,
            stdio,
        ),
    )
    .await
    {
        Ok(Ok(session)) => session,
        Ok(Err(error)) => return ConnectResult::Failed { error },
        Err(_) => return ConnectResult::TimedOut,
    };

    let instructions = session
        .peer_info()
        .and_then(|info| info.instructions.clone())
        .filter(|instructions| !instructions.trim().is_empty());
    apply_log_level(identity, server, &session, deadline).await;

    let offers = McpServerOffers::from_session(&session);
    match list_tool_definitions(identity, session.peer(), &server.tools, deadline).await {
        Ok(discovered) => ConnectResult::Ready(Box::new(ConnectedServer {
            session,
            discovered,
            instructions,
            progress,
            calls,
            events,
            offers,
            launch,
        })),
        Err(ToolDiscoveryError::Failed(error)) => {
            close_session(session).await;
            ConnectResult::Failed {
                // Reports display this error without anyhow's chain formatter.
                error: anyhow::anyhow!("MCP server `{identity}` failed tools/list: {error:#}"),
            }
        }
        Err(ToolDiscoveryError::TimedOut) => {
            close_session(session).await;
            ConnectResult::TimedOut
        }
    }
}

/// Filter before compiling output contracts, then validate the whole selected set
/// before publishing any definitions. A bad selected declaration fails discovery
/// without partially changing live slots; excluded declarations cannot block it.
async fn list_tool_definitions(
    identity: &str,
    peer: &Peer<RoleClient>,
    filter: &McpToolFilter,
    deadline: tokio::time::Instant,
) -> Result<McpToolDiscovery, ToolDiscoveryError> {
    let tools = tokio::time::timeout_at(deadline, peer.list_all_tools())
        .await
        .map_err(|_| ToolDiscoveryError::TimedOut)?
        .map_err(anyhow::Error::from)?;
    compile_tool_definitions(identity, tools, filter, deadline).await
}

async fn compile_tool_definitions(
    identity: &str,
    tools: Vec<rmcp::model::Tool>,
    filter: &McpToolFilter,
    deadline: tokio::time::Instant,
) -> Result<McpToolDiscovery, ToolDiscoveryError> {
    let mut discovered = McpToolDiscovery::default();
    for remote in tools {
        // Bound one poll to one schema, including when other servers share
        // this task. Check the absolute budget after every cancellation point.
        tokio::task::yield_now().await;
        if tokio::time::Instant::now() >= deadline {
            return Err(ToolDiscoveryError::TimedOut);
        }
        let name = remote.name.to_string();
        if !filter.includes(&name) {
            discovered.filtered_out_count += 1;
            continue;
        }
        let definition = McpToolDefinition::from_remote(identity, &name, &remote)
            .with_context(|| format!("MCP tool `{name}` has an unusable output schema"))?;
        discovered.definitions.push((name, definition));
    }
    // The last synchronous compilation can itself cross the deadline. Never
    // publish that batch, even though there is no subsequent yield to time out.
    if tokio::time::Instant::now() >= deadline {
        return Err(ToolDiscoveryError::TimedOut);
    }
    Ok(discovered)
}

/// Ask the server to emit logs at the configured level. A server that does not
/// declare `logging` is left alone; asking anyway would fail the request and
/// tell the user nothing useful.
///
/// This runs inside the startup deadline. Logging is optional, so a server that
/// never answers it must not push startup past the budget the user is told
/// about; it spends the remaining budget and startup then times out as usual.
async fn apply_log_level(
    identity: &str,
    server: &McpServerConfig,
    session: &McpSession,
    deadline: tokio::time::Instant,
) {
    let Some(level) = server.log_level else {
        return;
    };
    let declares_logging = session
        .peer_info()
        .is_some_and(|info| info.capabilities.logging.is_some());
    if !declares_logging {
        tracing::debug!(target: "rho_coding_agent::tools::mcp::session",
            server = %identity,
            "MCP server does not support logging; log_level was not applied"
        );
        return;
    }
    let level = match level {
        McpLogLevel::Debug => LoggingLevel::Debug,
        McpLogLevel::Info => LoggingLevel::Info,
        McpLogLevel::Notice => LoggingLevel::Notice,
        McpLogLevel::Warning => LoggingLevel::Warning,
        McpLogLevel::Error => LoggingLevel::Error,
        McpLogLevel::Critical => LoggingLevel::Critical,
        McpLogLevel::Alert => LoggingLevel::Alert,
        McpLogLevel::Emergency => LoggingLevel::Emergency,
    };
    let set_level = session.peer().set_level(SetLevelRequestParams::new(level));
    match tokio::time::timeout_at(deadline, set_level).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            tracing::warn!(target: "rho_coding_agent::tools::mcp::session", server = %identity, error = %error, "MCP logging/setLevel failed");
        }
        Err(_) => tracing::warn!(target: "rho_coding_agent::tools::mcp::session",
            server = %identity,
            limit_seconds = MCP_SERVER_STARTUP_BUDGET.as_secs(),
            "MCP logging/setLevel exhausted the server startup budget"
        ),
    }
}

/// The program a server's `command` names: a bare name on the session's
/// `path`, by its extensions too on Windows, where `npx` is `npx.cmd`. A
/// path with a separator resolves against this process's working directory.
fn find_command(command: &str, path: Option<&OsStr>) -> anyhow::Result<PathBuf> {
    let working_directory = std::env::current_dir()
        .context("cannot read the working directory to find the MCP server's `command`")?;
    let folders: Vec<_> = path.into_iter().flat_map(search_folders).collect();
    // `which` reads an empty list as the working directory.
    let folders = (!folders.is_empty())
        .then(|| std::env::join_paths(folders))
        .transpose()?;
    Ok(which::which_in(command, folders, working_directory)?)
}

/// Why [`find_command`] found no `command`: that it is in a relative folder
/// of `path`, which that skips, in one of the session's `workspaces`, if so.
fn not_found(command: &str, path: Option<&OsStr>, workspaces: &[PathBuf]) -> String {
    let bare = Path::new(command).components().count() == 1;
    let skipped = path
        .filter(|_| bare)
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|folder| !folder.is_absolute())
        .find(|folder| {
            workspaces.iter().any(|workspace| {
                which::which_in(command, Some(workspace.join(folder)), workspace).is_ok()
            })
        });
    match skipped {
        Some(folder) => format!(
            "the MCP server's `command` was found only in relative PATH entry `{}`, which Rho skips; set `command` to its full path",
            // An empty entry is the working directory.
            if folder.as_os_str().is_empty() { Path::new(".") } else { &folder }.display()
        ),
        None => "the program the MCP server's `command` names was not found".to_owned(),
    }
}

async fn establish_session(
    identity: &str,
    server: &McpServerConfig,
    handler: McpClientHandler,
    http_client: McpHttpClient,
    environment: &Ambient,
    secrets: &BTreeMap<String, String>,
    stdio: &McpStdio,
) -> anyhow::Result<McpSession> {
    prepare_server_filesystem(server)?;
    match &server.transport {
        McpTransport::Stdio {
            command,
            args,
            cwd,
            env,
            env_from_env,
            env_from_secret: _,
        } => {
            if command.trim().is_empty() {
                bail!("stdio command must not be empty");
            }
            let path = environment.path();
            let executable = find_command(command, path.as_deref())
                .with_context(|| not_found(command, path.as_deref(), &handler.roots().paths()))
                .map_err(McpStdioStartFailed)?;
            let mut command = tokio::process::Command::new(executable);
            command.args(args);
            if let Some(cwd) = cwd {
                command.current_dir(cwd);
            }
            // Start from the shared sanitized base. Servers opt into all other
            // inherited variables through `env_from_env`.
            apply_stdio_environment(
                &mut command,
                env,
                env_from_env,
                secrets,
                environment,
                rho_other_agents::paths::rho_home().as_deref(),
            )?;
            // Servers and anything they launch must not take over the TUI's terminal.
            #[cfg(unix)]
            rho_tools::process_session::start_new_session(command.as_std_mut());
            match stdio {
                McpStdio::Unwatched => {
                    // Child diagnostics must never write over the interactive
                    // terminal. MCP protocol logging and connection errors use
                    // host-owned reporting.
                    let (transport, _) = TokioChildProcess::builder(command)
                        .stderr(Stdio::null())
                        .spawn()
                        .with_context(|| format!("failed to spawn MCP server `{identity}`"))
                        .map_err(McpStdioStartFailed)?;
                    Ok(handler.serve(transport).await?)
                }
                McpStdio::Watched(watch) => {
                    let mut child = command
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped())
                        .kill_on_drop(true)
                        .spawn()
                        .with_context(|| format!("failed to spawn MCP server `{identity}`"))
                        .map_err(McpStdioStartFailed)?;
                    let (Some(stdin), Some(stdout), Some(stderr)) =
                        (child.stdin.take(), child.stdout.take(), child.stderr.take())
                    else {
                        bail!("MCP server `{identity}` started without piped standard streams");
                    };
                    watch.attach(child, stderr);
                    Ok(handler.serve((stdout, stdin)).await?)
                }
            }
        }
        McpTransport::StreamableHttp {
            url,
            headers: literal_headers,
            headers_from_env,
            headers_from_secret: _,
            oauth: _,
            allow_insecure_http,
        } => {
            validate::parse_remote_url_with(
                url,
                validate::McpHttpSecurity::from_allow_insecure_http(*allow_insecure_http),
            )?;
            let headers = resolve_headers(literal_headers, headers_from_env, environment, secrets)?;
            // Redirects are disabled on every client used here, so configured
            // headers and bearer tokens never cross origins through a
            // redirect. This satisfies the Agent Plugins header-forwarding
            // rule.
            let config =
                StreamableHttpClientTransportConfig::with_uri(url.clone()).custom_headers(headers);
            let transport = StreamableHttpClientTransport::with_client(
                McpTransportClient::new(http_client)?,
                config,
            );
            Ok(handler.serve(transport).await?)
        }
    }
}

pub(super) async fn close_session(mut session: McpSession) {
    match tokio::time::timeout(MCP_SESSION_CLOSE_BUDGET, session.close()).await {
        Ok(Ok(_)) => {}
        Ok(Err(error)) => {
            tracing::warn!(target: "rho_coding_agent::tools::mcp::session", error = %error, "MCP session shutdown failed");
        }
        Err(_) => {
            tracing::warn!(target: "rho_coding_agent::tools::mcp::session",
                limit_seconds = MCP_SESSION_CLOSE_BUDGET.as_secs(),
                "MCP session shutdown exceeded its close budget"
            );
        }
    }
}

/// Everything the per-session maintenance task needs to keep one server's
/// exported tools current.
pub(super) struct SessionMaintenance {
    pub(super) identity: String,
    pub(super) peer: Peer<RoleClient>,
    pub(super) server: McpServerConfig,
    /// Remote tool name to the slot backing its exported native tool.
    pub(super) slots: BTreeMap<String, Arc<McpToolSlot>>,
    pub(super) live: McpLiveServerState,
    pub(super) events: McpEventReceiver,
    /// Write access to this server's prompt and resource listings.
    pub(super) catalog: McpCatalogHandle,
    pub(super) offers: McpServerOffers,
}

/// Own the long-lived server-to-client work for one session.
///
/// The task ends when the handler drops, which happens when the session closes,
/// so shutdown needs no extra signal.
pub(super) async fn maintain_session(mut maintenance: SessionMaintenance) {
    let keepalive = matches!(
        maintenance.server.transport,
        McpTransport::StreamableHttp { .. }
    );
    let mut ticker = tokio::time::interval(MCP_KEEPALIVE_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // The first tick completes immediately; a ping right after the handshake
    // says nothing useful.
    ticker.tick().await;
    loop {
        tokio::select! {
            event = maintenance.events.recv() => match event {
                Some(McpServerEvent::ToolsChanged) => refresh_tools(&maintenance).await,
                // Gated on what the server declared, for the same reason the
                // connect-time listing is: a server that never offered the
                // primitive can only answer the request with an error.
                Some(McpServerEvent::PromptsChanged) if maintenance.offers.prompts => {
                    list_prompts(&maintenance.catalog).await;
                }
                Some(McpServerEvent::ResourcesChanged) if maintenance.offers.resources => {
                    list_resources(&maintenance.catalog).await;
                }
                Some(McpServerEvent::PromptsChanged | McpServerEvent::ResourcesChanged) => {}
                None => break,
            },
            _ = ticker.tick(), if keepalive => {
                if let Err(error) = ping(&maintenance.peer).await {
                    tracing::warn!(target: "rho_coding_agent::tools::mcp::session",
                        server = %maintenance.identity,
                        error = %error,
                        "MCP keepalive ping failed"
                    );
                    maintenance.live.mark_unreachable(error.to_string());
                } else {
                    maintenance.live.mark_reachable();
                }
            }
        }
    }
}

/// List the prompts and resources a server declared, once at startup.
///
/// A failure here disables neither the server nor its tools: prompts and
/// resources are things a person reaches for, and their absence is a smaller
/// problem than losing a working tool set.
pub(super) async fn list_offers(catalog: &McpCatalogHandle, offers: McpServerOffers) {
    if offers.prompts {
        list_prompts(catalog).await;
    }
    if offers.resources {
        list_resources(catalog).await;
    }
}

async fn list_prompts(catalog: &McpCatalogHandle) {
    match catalog.peer().list_all_prompts().await {
        Ok(prompts) => {
            catalog.set_prompts(catalog::prompts_from_remote(catalog.identity(), prompts))
        }
        Err(error) => tracing::warn!(target: "rho_coding_agent::tools::mcp::session",
            server = %catalog.identity(),
            error = %error,
            "MCP prompts/list failed; this server offers no prompts this session"
        ),
    }
}

async fn list_resources(catalog: &McpCatalogHandle) {
    let (concrete, templates) = tokio::join!(
        catalog.peer().list_all_resources(),
        catalog.peer().list_all_resource_templates(),
    );
    // A server may offer concrete resources, templates, or both. One failing
    // must not discard the other.
    if concrete.is_err() && templates.is_err() {
        tracing::warn!(target: "rho_coding_agent::tools::mcp::session",
            server = %catalog.identity(),
            "MCP resource listing failed; this server offers no resources this session"
        );
        return;
    }
    catalog.set_resources(catalog::resources_from_remote(
        catalog.identity(),
        concrete.unwrap_or_default(),
        templates.unwrap_or_default(),
    ));
}

/// Send an MCP `ping`. rmcp exposes no typed helper for it on the client peer,
/// so the request goes out through the generic path, under the request budget
/// rmcp applies to the handle: an unanswered ping fails and tells the server the
/// request was cancelled rather than holding the maintenance task.
async fn ping(peer: &Peer<RoleClient>) -> Result<(), rmcp::service::ServiceError> {
    let mut options = PeerRequestOptions::no_options();
    options.timeout = Some(MCP_MAINTENANCE_REQUEST_BUDGET);
    peer.send_cancellable_request(
        rmcp::model::ClientRequest::PingRequest(rmcp::model::PingRequest::default()),
        options,
    )
    .await?
    .await_response()
    .await
    .map(|_| ())
}

/// Re-run discovery and reconcile it against the tools exported at startup.
///
/// Revised descriptions and schemas reach the model on the next turn, because
/// Rho reads each tool's spec when it builds a run. A tool the server withdrew
/// starts failing with a clear reason. A tool the server added cannot join the
/// registry mid-session, so it is recorded for `/mcp` to report instead of
/// being silently dropped.
///
/// rmcp's paginated helper takes no request options, so the whole refresh runs
/// under one budget instead of rmcp's per-request one. That bounds a server that
/// answers pages slowly as well as one that never answers at all.
async fn refresh_tools(maintenance: &SessionMaintenance) {
    let deadline = tokio::time::Instant::now() + MCP_MAINTENANCE_REQUEST_BUDGET;
    let discovered = match list_tool_definitions(
        &maintenance.identity,
        &maintenance.peer,
        &maintenance.server.tools,
        deadline,
    )
    .await
    {
        Ok(discovered) => discovered,
        Err(ToolDiscoveryError::Failed(error)) => {
            tracing::warn!(target: "rho_coding_agent::tools::mcp::session",
                server = %maintenance.identity,
                error = %format!("{error:#}"),
                "MCP tools/list refresh failed"
            );
            return;
        }
        Err(ToolDiscoveryError::TimedOut) => {
            tracing::warn!(target: "rho_coding_agent::tools::mcp::session",
                server = %maintenance.identity,
                limit_seconds = MCP_MAINTENANCE_REQUEST_BUDGET.as_secs(),
                "MCP tools/list refresh exceeded its budget"
            );
            return;
        }
    };

    let mut present = std::collections::HashSet::new();
    let mut added = Vec::new();
    let mut hints = BTreeMap::new();
    for (remote_name, definition) in discovered.definitions {
        hints.insert(remote_name.clone(), definition.read_only_hint);
        match maintenance.slots.get(&remote_name) {
            Some(slot) => {
                present.insert(remote_name.clone());
                if slot.refresh(definition) {
                    tracing::info!(target: "rho_coding_agent::tools::mcp::session",
                        server = %maintenance.identity,
                        tool = %remote_name,
                        "MCP tool definition updated"
                    );
                }
            }
            None => added.push(remote_name),
        }
    }

    let removed = maintenance
        .slots
        .iter()
        .filter(|(name, _)| !present.contains(name.as_str()))
        .map(|(name, slot)| {
            slot.withdraw();
            name.clone()
        })
        .collect::<Vec<_>>();
    maintenance.live.record_tool_changes(added, removed, hints);
}

/// Gives a stdio server the base set from `environment`, which says where the
/// session's daemon is (`rho_home`, see [`rho_host_process::child_env::apply_base`]), and
/// the session's caller context and id, then its config's `env`, then its
/// `env_from_env` read from `environment`, then `secrets`, the values of its
/// `env_from_secret` by name.
fn apply_stdio_environment(
    command: &mut tokio::process::Command,
    env: &BTreeMap<String, String>,
    env_from_env: &BTreeMap<String, String>,
    secrets: &BTreeMap<String, String>,
    environment: &Ambient,
    rho_home: Option<&Path>,
) -> anyhow::Result<()> {
    rho_host_process::child_env::apply_base(command, rho_home, |name| environment.read_os(name));
    // A `rho mcp serve` registered as a session's server starts from the
    // session's depth and scope, so its caps hold across hops (#1672). Each
    // call then carries the session's current ones (#1765). A server that
    // runs commands for the agent says whose they are, as its shell does.
    let context = crate::caller_context::ENV_NAMES;
    for name in context.into_iter().chain([SESSION_ID_ENV]) {
        if let Some(value) = environment.read_os(name) {
            command.env(name, value);
        }
    }
    command.envs(env);
    for (name, variable) in env_from_env {
        let value = environment.read(variable).with_context(|| {
            format!("the environment variable that MCP child variable `{name}` takes its value from is not set")
        })?;
        command.env(name, value);
    }
    command.envs(secrets);
    Ok(())
}

pub(super) fn prepare_server_filesystem(server: &McpServerConfig) -> anyhow::Result<()> {
    let Some(policy) = &server.filesystem else {
        return Ok(());
    };
    let storage = Workspace::new(&policy.directory_root).with_context(|| {
        format!(
            "cannot resolve package storage root `{}`",
            policy.directory_root.display()
        )
    })?;
    let requested_directory = storage.root().join(&policy.directory_relative_to_root);
    let directory = storage
        .resolve_for_write(&requested_directory)
        .with_context(|| {
            format!(
                "package data directory `{}` escapes its storage root",
                requested_directory.display()
            )
        })?;
    std::fs::create_dir_all(directory.path()).with_context(|| {
        format!(
            "cannot create package data directory `{}`",
            directory.path().display()
        )
    })?;
    storage
        .resolve_for_read(directory.path())
        .with_context(|| {
            format!(
                "cannot revalidate package data directory `{}` after creation",
                directory.path().display()
            )
        })?;

    let (primary_root, granted_roots) = policy
        .allowed_roots
        .split_first()
        .context("package MCP filesystem policy has no allowed roots")?;
    let mut allowed = Workspace::new(primary_root).with_context(|| {
        format!(
            "cannot resolve allowed MCP root `{}`",
            primary_root.display()
        )
    })?;
    for root in granted_roots {
        allowed = allowed
            .with_granted_root(root)
            .with_context(|| format!("cannot resolve allowed MCP root `{}`", root.display()))?;
    }
    if let McpTransport::Stdio { command, cwd, .. } = &server.transport {
        let command_path = Path::new(command);
        if command_path.is_absolute() {
            allowed.resolve_for_read(command_path).with_context(|| {
                format!(
                    "MCP command `{}` escapes its permitted roots",
                    command_path.display()
                )
            })?;
        }
        if let Some(cwd) = cwd {
            allowed.resolve_for_read(cwd).with_context(|| {
                format!(
                    "MCP working directory `{}` escapes its permitted roots",
                    cwd.display()
                )
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
