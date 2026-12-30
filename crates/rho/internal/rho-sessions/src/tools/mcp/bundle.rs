//! A session's connected MCP servers ([`McpBundle`]): starting them, and
//! reconciling them with config again on a reload, which restarts only the
//! servers whose start changed.

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use rho_sdk::tool::Tool;

use super::{
    report::{self, McpLiveServerState},
    session::{self, ConnectResult, ConnectedServer, McpLaunch, McpSession, SessionMaintenance},
    stdio_watch::McpStdio,
    tool::{McpTool, McpToolSlot},
    McpCatalog, McpConnectOutcome, McpLoadMode, McpServerReport, McpSessionOptions,
    McpSessionReport, McpToolReport, McpTransportSummary,
};
use crate::config::mcp::{McpConfig, McpServerConfig};
use crate::session_environment::SessionEnvironment;

/// The connected servers of a session, by identity, and the tools they
/// export.
pub struct McpBundle {
    /// Every server's tools, in identity order.
    tools: Vec<Arc<dyn Tool>>,
    servers: BTreeMap<String, LiveServer>,
}

/// One connected server.
struct LiveServer {
    launch: McpLaunch,
    tools: Vec<Arc<dyn Tool>>,
    report: McpServerReport,
    live: McpLiveServerState,
    /// Taken once when it closes; its tools hold independent peer handles.
    session: tokio::sync::Mutex<Option<McpSession>>,
    /// Aborted before the session closes, so a refresh cannot race teardown.
    maintenance: tokio::task::JoinHandle<()>,
}

impl LiveServer {
    async fn close(&self) {
        self.maintenance.abort();
        let session = self.session.lock().await.take();
        if let Some(session) = session {
            session::close_session(session).await;
        }
    }

    /// Whether a reload may keep it running: it is still connected, its
    /// tool list and reachability are as they were at start, so the
    /// registry still matches it, and it would start the same way now.
    /// Tools a server added after start join the registry only when it
    /// restarts. A start that cannot be known now, as when the credential
    /// store does not answer, keeps it: restarting would fail the same way.
    async fn keepable(
        &self,
        identity: &str,
        now: &McpServerConfig,
        options: &McpSessionOptions,
    ) -> bool {
        let connected = self
            .session
            .lock()
            .await
            .as_ref()
            .is_some_and(|session| !session.peer().is_transport_closed());
        if !connected || self.live.needs_restart() {
            return false;
        }
        match McpLaunch::now(identity, now, options).await {
            Ok(launch) => launch == self.launch,
            Err(error) => {
                tracing::warn!(target: "rho_coding_agent::tools::mcp::bundle", server = %identity, error = %format!("{error:#}"), "could not read what an MCP server would start from; keeping it");
                true
            }
        }
    }
}

/// What [`McpBundle::reload`] did.
pub(crate) struct McpReload {
    pub(crate) outcome: McpConnectOutcome,
    pub(crate) changes: McpReloadChanges,
    /// The tools of the servers it closed.
    pub(crate) retired: Vec<Arc<dyn Tool>>,
    /// The tools of the servers it started.
    pub(crate) added: Vec<Arc<dyn Tool>>,
}

/// What a reload did with each server, by identity, in identity order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct McpReloadChanges {
    /// Running servers left as they were.
    pub kept: Vec<String>,
    /// Enabled servers it started, restarted ones included; each one's
    /// report says whether it connected.
    pub started: Vec<String>,
    /// Running servers it closed because config no longer enables them.
    pub stopped: Vec<String>,
}

impl McpBundle {
    /// Connect enabled servers in parallel and discover their tools. Always
    /// returns a structured inventory. The no-enabled-server path exits before
    /// allocating a transport, client, task, or bundle.
    pub(crate) async fn connect(
        config: &McpConfig,
        options: McpSessionOptions,
    ) -> McpConnectOutcome {
        start(McpCatalog::default(), BTreeMap::new(), config, &options).await
    }

    /// Brings `previous`, a session's running servers, in line with
    /// `config`: a server that would start the same way keeps running, with
    /// its tools and its session's state; one config no longer enables, or
    /// whose start changed, is closed; every enabled server not kept is
    /// started. Servers close before any starts, so one that holds a
    /// resource, such as a port or a browser profile, lets go of it first.
    /// `catalog` is the session's, which keeps the kept servers' entries.
    pub(crate) async fn reload(
        previous: Option<Self>,
        catalog: McpCatalog,
        config: &McpConfig,
        options: &McpSessionOptions,
    ) -> McpReload {
        let mut changes = McpReloadChanges::default();
        let mut kept = BTreeMap::new();
        let mut closing = Vec::new();
        // Every server's keep check at once, so a credential store that
        // stops answering costs the reload one startup budget, not one per
        // server.
        let checked = futures_util::future::join_all(
            previous
                .map(|bundle| bundle.servers)
                .unwrap_or_default()
                .into_iter()
                .map(|(identity, server)| async move {
                    let wanted = config
                        .servers
                        .get(&identity)
                        .filter(|wanted| wanted.enabled);
                    let keep = match wanted {
                        Some(wanted) => server.keepable(&identity, wanted, options).await,
                        None => false,
                    };
                    (identity, server, wanted.is_some(), keep)
                }),
        )
        .await;
        for (identity, server, wanted, keep) in checked {
            if keep {
                changes.kept.push(identity.clone());
                kept.insert(identity, server);
            } else {
                if !wanted {
                    changes.stopped.push(identity.clone());
                }
                catalog.unregister(&identity);
                closing.push(server);
            }
        }
        futures_util::future::join_all(closing.iter().map(LiveServer::close)).await;
        let retired = closing
            .into_iter()
            .flat_map(|server| server.tools)
            .collect();
        changes.started = to_start(config, &kept)
            .map(|(identity, _)| identity.clone())
            .collect();
        let outcome = start(catalog, kept, config, options).await;
        let added = outcome
            .bundle
            .iter()
            .flat_map(|bundle| &bundle.servers)
            .filter(|(identity, _)| changes.started.contains(identity))
            .flat_map(|(_, server)| server.tools.iter().cloned())
            .collect();
        McpReload {
            outcome,
            changes,
            retired,
            added,
        }
    }

    /// Every server's tools, in identity order. Servers can export hundreds
    /// of tools, so a registry hides them behind `codemode`.
    pub(crate) fn tools(&self) -> &[Arc<dyn Tool>] {
        &self.tools
    }

    /// Close every server.
    pub async fn close(&self) {
        futures_util::future::join_all(self.servers.values().map(LiveServer::close)).await;
    }
}

#[cfg(test)]
impl McpBundle {
    /// Server `identity`'s peer, for tests that call it directly.
    pub(super) async fn peer(&self, identity: &str) -> rmcp::Peer<rmcp::RoleClient> {
        let session = self.servers[identity].session.lock().await;
        session.as_ref().expect("server open").peer().clone()
    }
}

/// The servers `config` enables that `kept` does not hold, which a start
/// connects.
fn to_start<'a>(
    config: &'a McpConfig,
    kept: &'a BTreeMap<String, LiveServer>,
) -> impl Iterator<Item = (&'a String, &'a McpServerConfig)> {
    config
        .servers
        .iter()
        .filter(|(identity, server)| server.enabled && !kept.contains_key(*identity))
}

/// Starts every server `config` enables that `kept` does not hold, beside
/// the kept ones, registering the new ones in `catalog`.
async fn start(
    catalog: McpCatalog,
    kept: BTreeMap<String, LiveServer>,
    config: &McpConfig,
    options: &McpSessionOptions,
) -> McpConnectOutcome {
    let mut servers = Vec::with_capacity(config.servers.len() + config.invalid_servers.len());

    for invalid in &config.invalid_servers {
        tracing::warn!(target: "rho_coding_agent::tools::mcp::bundle",
            server = %invalid.identity,
            error = %invalid.error,
            "ignoring invalid MCP server configuration"
        );
        servers.push(McpServerReport::invalid(
            invalid.identity.clone(),
            invalid.error.clone(),
        ));
    }

    for (identity, server) in &config.servers {
        if !server.enabled {
            servers.push(McpServerReport::disabled(identity.clone(), server));
        }
    }

    let to_start = to_start(config, &kept).collect::<Vec<_>>();
    if to_start.is_empty() && kept.is_empty() {
        servers.sort_by(|left, right| left.identity.cmp(&right.identity));
        return McpConnectOutcome {
            report: McpSessionReport {
                mode: McpLoadMode::Native,
                servers,
            },
            bundle: None,
            catalog,
        };
    }

    #[cfg(test)]
    if !to_start.is_empty() {
        super::MCP_RUNTIME_CONSTRUCTIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    let connect_jobs = to_start.into_iter().map(|(identity, server)| {
        let identity = identity.clone();
        let server = server.clone();
        async move {
            let transport = McpTransportSummary::from_server(&server);
            let begun = options.sightings.begin(&identity);
            let result =
                session::connect_server_bounded(&identity, &server, options, &McpStdio::Unwatched)
                    .await;
            let ended = options.sightings.end(begun);
            (identity, server, transport, result, ended)
        }
    });
    // BTreeMap iteration order is preserved by join_all input order.
    let connect_results = futures_util::future::join_all(connect_jobs).await;

    let mut bundle = McpBundleBuilder::new(
        options.max_output_bytes,
        &options.environment,
        catalog,
        kept,
    );
    let mut started = Vec::with_capacity(connect_results.len());
    for (identity, server, transport, result, ended) in connect_results {
        started.push((identity.clone(), server.clone(), ended));
        let connected = match result {
            ConnectResult::Ready(connected) => connected,
            ConnectResult::Failed { error } => {
                tracing::warn!(target: "rho_coding_agent::tools::mcp::bundle", server = %identity, error = %error, "MCP server failed to initialize");
                servers.push(McpServerReport::failed(
                    identity,
                    transport,
                    error.to_string(),
                ));
                continue;
            }
            ConnectResult::NeedsLogin { error } => {
                tracing::info!(target: "rho_coding_agent::tools::mcp::bundle", server = %identity, "MCP server needs a sign-in");
                servers.push(McpServerReport::needs_login(
                    identity,
                    transport,
                    error.to_string(),
                ));
                continue;
            }
            ConnectResult::NeedsSecrets { missing } => {
                tracing::warn!(target: "rho_coding_agent::tools::mcp::bundle", server = %identity, missing = ?missing, "MCP server needs stored secrets");
                servers.push(McpServerReport::needs_secrets(identity, transport, missing));
                continue;
            }
            ConnectResult::TimedOut => {
                tracing::warn!(target: "rho_coding_agent::tools::mcp::bundle",
                    server = %identity,
                    limit_seconds = session::MCP_SERVER_STARTUP_BUDGET.as_secs(),
                    "MCP server exceeded its startup budget"
                );
                servers.push(McpServerReport::timed_out(
                    identity,
                    transport,
                    session::MCP_SERVER_STARTUP_BUDGET.as_secs(),
                ));
                continue;
            }
        };
        bundle
            .register(identity, server, transport, *connected)
            .await;
    }

    servers.extend(bundle.servers.values().map(|server| server.report.clone()));
    servers.sort_by(|left, right| left.identity.cmp(&right.identity));
    for (identity, server, ended) in started {
        let outcome = servers
            .iter()
            .find(|report| report.identity == identity)
            .and_then(McpServerReport::seen_outcome);
        if let Some(outcome) = outcome {
            options.sightings.record(&identity, &server, outcome, ended);
        }
    }
    let catalog = bundle.catalog.clone();
    McpConnectOutcome {
        report: McpSessionReport {
            mode: McpLoadMode::Native,
            servers,
        },
        bundle: bundle.build(),
        catalog,
    }
}

/// Accumulates connected servers while they finish connecting, so `start`
/// stays a readable pass over the results.
struct McpBundleBuilder {
    max_output_bytes: usize,
    environment: SessionEnvironment,
    servers: BTreeMap<String, LiveServer>,
    registered_names: HashSet<String>,
    catalog: McpCatalog,
}

impl McpBundleBuilder {
    /// A builder holding `kept`, whose tool names stay taken.
    fn new(
        max_output_bytes: usize,
        environment: &SessionEnvironment,
        catalog: McpCatalog,
        kept: BTreeMap<String, LiveServer>,
    ) -> Self {
        let registered_names = kept
            .values()
            .flat_map(|server| server.tools.iter().map(|tool| tool.spec().name))
            .collect();
        Self {
            max_output_bytes,
            environment: environment.clone(),
            servers: kept,
            registered_names,
            catalog,
        }
    }

    async fn register(
        &mut self,
        identity: String,
        server: McpServerConfig,
        transport: McpTransportSummary,
        connected: ConnectedServer,
    ) {
        let ConnectedServer {
            session,
            discovered,
            instructions,
            progress,
            calls,
            events,
            offers,
            launch,
        } = connected;
        let mut tools: Vec<Arc<dyn Tool>> = Vec::new();
        let mut exported = Vec::new();
        let mut slots = BTreeMap::new();
        let filtered_out_count = discovered.filtered_out_count;
        let mut collision_skipped_count = 0usize;
        for (remote_name, definition) in discovered.definitions {
            let name = definition.spec.name.clone();
            if !self.registered_names.insert(name.clone()) {
                tracing::warn!(target: "rho_coding_agent::tools::mcp::bundle", server = %identity, tool = %remote_name, exported = %name, "MCP tool name collision; ignoring tool");
                collision_skipped_count += 1;
                continue;
            }
            let read_only_hint = definition.read_only_hint;
            let slot = Arc::new(McpToolSlot::new(definition));
            slots.insert(remote_name.clone(), Arc::clone(&slot));
            tools.push(Arc::new(McpTool {
                slot,
                identity: identity.clone(),
                remote_name: remote_name.clone(),
                peer: session.peer().clone(),
                progress: progress.clone(),
                calls: calls.clone(),
                transport: server.transport.clone(),
                max_output_bytes: self.max_output_bytes,
                environment: self.environment.clone(),
            }));
            exported.push(McpToolReport {
                remote_name,
                exported_name: name,
                read_only_hint,
            });
        }

        let catalog = self
            .catalog
            .register(identity.clone(), session.peer().clone(), offers);
        // Prompts and resources are listed before the session goes live, so the
        // first `/` or `@` a user types already matches.
        session::list_offers(&catalog, offers).await;
        let live = McpLiveServerState::default();
        let maintenance = tokio::spawn(session::maintain_session(SessionMaintenance {
            identity: identity.clone(),
            peer: session.peer().clone(),
            server,
            slots,
            live: live.clone(),
            events,
            catalog,
            offers,
        }));
        let report = McpServerReport::connected(report::ConnectedServerReport {
            identity: identity.clone(),
            transport,
            tools: exported,
            instructions,
            live: live.clone(),
            filtered_out_count,
            collision_skipped_count,
        });
        self.servers.insert(
            identity,
            LiveServer {
                launch,
                tools,
                report,
                live,
                session: tokio::sync::Mutex::new(Some(session)),
                maintenance,
            },
        );
    }

    fn build(self) -> Option<McpBundle> {
        if self.servers.is_empty() {
            return None;
        }
        Some(McpBundle {
            tools: self
                .servers
                .values()
                .flat_map(|server| server.tools.iter().cloned())
                .collect(),
            servers: self.servers,
        })
    }
}

#[cfg(all(test, unix))]
#[path = "bundle_tests.rs"]
mod tests;
