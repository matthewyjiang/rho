//! Structured MCP session inventory for CLI and TUI consumers.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use rho_protocol::{
    McpSecretSlot, McpSeenOutcome, SessionMcpInventoryAnswer, SessionMcpMode,
    SessionMcpServerAnswer, SessionMcpStatus,
};
use serde::Serialize;

use super::exported_name::{McpToolIdentity, McpToolNames};
use crate::config::mcp::{McpConfig, McpServerConfig, McpTransport};

/// Facts about a connected server that only exist after startup.
///
/// The rest of a report is a startup snapshot. A server can revise its tool list
/// and a remote session can go unreachable while the session runs, so those two
/// live behind a shared handle the session's maintenance task writes and the
/// `/mcp` inventory reads.
#[derive(Clone, Debug, Default)]
pub(crate) struct McpLiveServerState {
    inner: Arc<Mutex<LiveServerFacts>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct LiveServerFacts {
    /// Tools discovered after startup. They join the session's tools only
    /// when the server restarts, as `/mcp reload` does for it.
    pub(crate) added_tools: Vec<String>,
    /// Tools the server withdrew. They stay registered and fail when called.
    pub(crate) removed_tools: Vec<String>,
    /// What the server says now of whether each tool it lists only reads,
    /// once it revised its list. `rho mcp show --json` has no need of it: it
    /// prints what each tool said as the server started.
    #[serde(skip)]
    pub(crate) read_only_hints: BTreeMap<String, Option<bool>>,
    /// Why the last keepalive ping failed, if it did.
    pub(crate) unreachable: Option<String>,
}

impl McpLiveServerState {
    pub(crate) fn snapshot(&self) -> LiveServerFacts {
        self.lock().clone()
    }

    /// Refreshed hints alone leave the registered tools usable.
    pub(super) fn needs_restart(&self) -> bool {
        let facts = self.lock();
        facts.unreachable.is_some()
            || !facts.added_tools.is_empty()
            || !facts.removed_tools.is_empty()
    }

    pub(crate) fn record_tool_changes(
        &self,
        added: Vec<String>,
        removed: Vec<String>,
        read_only_hints: BTreeMap<String, Option<bool>>,
    ) {
        let mut facts = self.lock();
        facts.read_only_hints = read_only_hints;
        facts.added_tools = added;
        facts.removed_tools = removed;
    }

    pub(crate) fn mark_unreachable(&self, reason: String) {
        self.lock().unreachable = Some(reason);
    }

    pub(crate) fn mark_reachable(&self) {
        self.lock().unreachable = None;
    }

    /// A poisoned lock still holds a valid fact set, so recover rather than
    /// fail an inventory read on an unrelated panic.
    fn lock(&self) -> std::sync::MutexGuard<'_, LiveServerFacts> {
        self.inner.lock().unwrap_or_else(|error| error.into_inner())
    }
}

impl PartialEq for McpLiveServerState {
    fn eq(&self, other: &Self) -> bool {
        self.snapshot() == other.snapshot()
    }
}

impl Eq for McpLiveServerState {}

/// How the current process treated MCP configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum McpLoadMode {
    #[default]
    Native,
    UnsupportedAgent,
    ToolsDisabled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum McpServerStatus {
    Connected,
    Connecting,
    Disabled,
    InvalidConfig,
    Failed,
    TimedOut,
    NotLoaded,
    NeedsSecret,
    NeedsLogin,
}

impl McpServerStatus {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Connected => "connected",
            Self::Connecting => "connecting",
            Self::Disabled => "disabled",
            Self::InvalidConfig => "invalid",
            Self::Failed => "failed",
            Self::TimedOut => "timeout",
            Self::NotLoaded => "not loaded",
            Self::NeedsSecret => "needs secret",
            Self::NeedsLogin => "needs sign-in",
        }
    }
}

/// Transport facts safe to show in UI and CLI output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum McpTransportSummary {
    Stdio { command: String, args: Vec<String> },
    StreamableHttp { url: String },
}

impl McpTransportSummary {
    pub(crate) fn from_server(server: &McpServerConfig) -> Self {
        match &server.transport {
            McpTransport::Stdio { command, args, .. } => Self::Stdio {
                command: command.clone(),
                args: args.clone(),
            },
            McpTransport::StreamableHttp { url, .. } => Self::StreamableHttp { url: url.clone() },
        }
    }

    pub(crate) fn kind_label(&self) -> &'static str {
        match self {
            Self::Stdio { .. } => "stdio",
            Self::StreamableHttp { .. } => "streamable_http",
        }
    }

    pub(crate) fn endpoint_summary(&self) -> String {
        match self {
            Self::Stdio { command, args } if args.is_empty() => command.clone(),
            Self::Stdio { command, args } => format!("{command} {}", args.join(" ")),
            Self::StreamableHttp { url } => url.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct McpToolReport {
    pub(crate) remote_name: String,
    pub(crate) exported_name: String,
    /// Whether the server says the tool only reads, when it says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) read_only_hint: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum McpServerState {
    Connected {
        tools: Vec<McpToolReport>,
        /// Server-authored `initialize` guidance for the model.
        instructions: Option<String>,
        live: McpLiveServerState,
        filtered_out_count: usize,
        collision_skipped_count: usize,
    },
    Connecting,
    Disabled,
    InvalidConfig {
        error: McpServerError,
    },
    Failed {
        error: McpServerError,
    },
    TimedOut {
        error: McpServerError,
        limit_secs: u64,
    },
    NotLoaded,
    /// The stored secrets it reads that hold no value, so it was not started.
    NeedsSecrets {
        error: McpServerError,
        missing: Vec<McpSecretSlot>,
    },
    /// It signs in with OAuth and no stored tokens let it connect, so it was
    /// not started.
    NeedsLogin {
        error: McpServerError,
    },
}

/// Why a server is not usable, as every report shows it: on one line, since
/// a TOML error may span several or end in a newline. Every error a report
/// records is built here, so none skips that.
#[derive(Clone, Debug, PartialEq, Eq)]
struct McpServerError(String);

impl McpServerError {
    fn new(error: &str) -> Self {
        Self(error.split_whitespace().collect::<Vec<_>>().join(" "))
    }
}

impl McpServerState {
    const fn status(&self) -> McpServerStatus {
        match self {
            Self::Connected { .. } => McpServerStatus::Connected,
            Self::Connecting => McpServerStatus::Connecting,
            Self::Disabled => McpServerStatus::Disabled,
            Self::InvalidConfig { .. } => McpServerStatus::InvalidConfig,
            Self::Failed { .. } => McpServerStatus::Failed,
            Self::TimedOut { .. } => McpServerStatus::TimedOut,
            Self::NotLoaded => McpServerStatus::NotLoaded,
            Self::NeedsSecrets { .. } => McpServerStatus::NeedsSecret,
            Self::NeedsLogin { .. } => McpServerStatus::NeedsLogin,
        }
    }

    const fn enabled(&self) -> bool {
        match self {
            Self::Connected { .. }
            | Self::Connecting
            | Self::Failed { .. }
            | Self::TimedOut { .. }
            | Self::NotLoaded
            | Self::NeedsSecrets { .. }
            | Self::NeedsLogin { .. } => true,
            Self::Disabled | Self::InvalidConfig { .. } => false,
        }
    }

    fn error(&self) -> Option<&str> {
        match self {
            Self::InvalidConfig { error }
            | Self::Failed { error }
            | Self::TimedOut { error, .. }
            | Self::NeedsSecrets { error, .. }
            | Self::NeedsLogin { error } => Some(&error.0),
            Self::Connected { .. } | Self::Connecting | Self::Disabled | Self::NotLoaded => None,
        }
    }

    fn missing_secrets(&self) -> &[McpSecretSlot] {
        match self {
            Self::NeedsSecrets { missing, .. } => missing,
            Self::Connected { .. }
            | Self::Connecting
            | Self::Disabled
            | Self::InvalidConfig { .. }
            | Self::Failed { .. }
            | Self::TimedOut { .. }
            | Self::NotLoaded
            | Self::NeedsLogin { .. } => &[],
        }
    }

    fn tools(&self) -> &[McpToolReport] {
        match self {
            Self::Connected { tools, .. } => tools,
            Self::Connecting
            | Self::Disabled
            | Self::InvalidConfig { .. }
            | Self::Failed { .. }
            | Self::TimedOut { .. }
            | Self::NotLoaded
            | Self::NeedsSecrets { .. }
            | Self::NeedsLogin { .. } => &[],
        }
    }

    const fn filtered_out_count(&self) -> usize {
        match self {
            Self::Connected {
                filtered_out_count, ..
            } => *filtered_out_count,
            Self::Connecting
            | Self::Disabled
            | Self::InvalidConfig { .. }
            | Self::Failed { .. }
            | Self::TimedOut { .. }
            | Self::NotLoaded
            | Self::NeedsSecrets { .. }
            | Self::NeedsLogin { .. } => 0,
        }
    }

    const fn collision_skipped_count(&self) -> usize {
        match self {
            Self::Connected {
                collision_skipped_count,
                ..
            } => *collision_skipped_count,
            Self::Connecting
            | Self::Disabled
            | Self::InvalidConfig { .. }
            | Self::Failed { .. }
            | Self::TimedOut { .. }
            | Self::NotLoaded
            | Self::NeedsSecrets { .. }
            | Self::NeedsLogin { .. } => 0,
        }
    }

    fn instructions(&self) -> Option<&str> {
        match self {
            Self::Connected { instructions, .. } => instructions.as_deref(),
            Self::Connecting
            | Self::Disabled
            | Self::InvalidConfig { .. }
            | Self::Failed { .. }
            | Self::TimedOut { .. }
            | Self::NotLoaded
            | Self::NeedsSecrets { .. }
            | Self::NeedsLogin { .. } => None,
        }
    }

    fn live(&self) -> LiveServerFacts {
        match self {
            Self::Connected { live, .. } => live.snapshot(),
            Self::Connecting
            | Self::Disabled
            | Self::InvalidConfig { .. }
            | Self::Failed { .. }
            | Self::TimedOut { .. }
            | Self::NotLoaded
            | Self::NeedsSecrets { .. }
            | Self::NeedsLogin { .. } => LiveServerFacts::default(),
        }
    }
}

/// Inputs for a connected server's inventory row. Named because the row carries
/// enough independent facts that positional arguments stop being readable.
pub(crate) struct ConnectedServerReport {
    pub(crate) identity: String,
    pub(crate) transport: McpTransportSummary,
    pub(crate) tools: Vec<McpToolReport>,
    pub(crate) instructions: Option<String>,
    pub(crate) live: McpLiveServerState,
    pub(crate) filtered_out_count: usize,
    pub(crate) collision_skipped_count: usize,
}

/// Per-server inventory row. The state enum prevents contradictory status,
/// error, enabled, and tool combinations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct McpServerReport {
    pub(crate) identity: String,
    pub(crate) transport: Option<McpTransportSummary>,
    state: McpServerState,
}

impl Serialize for McpServerReport {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        #[derive(Serialize)]
        struct Wire<'a> {
            identity: &'a str,
            enabled: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            transport: Option<&'a McpTransportSummary>,
            status: McpServerStatus,
            #[serde(skip_serializing_if = "Option::is_none")]
            error: Option<&'a str>,
            #[serde(skip_serializing_if = "<[_]>::is_empty")]
            missing_secrets: &'a [McpSecretSlot],
            tools: &'a [McpToolReport],
            filtered_out_count: usize,
            collision_skipped_count: usize,
            #[serde(skip_serializing_if = "Option::is_none")]
            instructions: Option<&'a str>,
            #[serde(flatten)]
            live: LiveServerFacts,
        }

        Wire {
            identity: &self.identity,
            enabled: self.enabled(),
            transport: self.transport.as_ref(),
            status: self.status(),
            error: self.error(),
            missing_secrets: self.missing_secrets(),
            tools: self.tools(),
            filtered_out_count: self.filtered_out_count(),
            collision_skipped_count: self.collision_skipped_count(),
            instructions: self.instructions(),
            live: self.live(),
        }
        .serialize(serializer)
    }
}

impl McpServerReport {
    pub(crate) fn disabled(identity: impl Into<String>, server: &McpServerConfig) -> Self {
        Self {
            identity: identity.into(),
            transport: Some(McpTransportSummary::from_server(server)),
            state: McpServerState::Disabled,
        }
    }

    pub(crate) fn invalid(identity: impl Into<String>, error: impl AsRef<str>) -> Self {
        Self {
            identity: identity.into(),
            transport: None,
            state: McpServerState::InvalidConfig {
                error: McpServerError::new(error.as_ref()),
            },
        }
    }

    pub(crate) fn connecting(identity: impl Into<String>, server: &McpServerConfig) -> Self {
        Self {
            identity: identity.into(),
            transport: Some(McpTransportSummary::from_server(server)),
            state: if server.enabled {
                McpServerState::Connecting
            } else {
                McpServerState::Disabled
            },
        }
    }

    pub(crate) fn not_loaded(identity: impl Into<String>, server: &McpServerConfig) -> Self {
        Self {
            identity: identity.into(),
            transport: Some(McpTransportSummary::from_server(server)),
            state: if server.enabled {
                McpServerState::NotLoaded
            } else {
                McpServerState::Disabled
            },
        }
    }

    pub(crate) fn timed_out(
        identity: impl Into<String>,
        transport: McpTransportSummary,
        limit_seconds: u64,
    ) -> Self {
        Self {
            identity: identity.into(),
            transport: Some(transport),
            state: McpServerState::TimedOut {
                error: McpServerError::new(&format!("exceeded {limit_seconds}s startup budget")),
                limit_secs: limit_seconds,
            },
        }
    }

    /// A server not started because the stored secrets `missing` hold no
    /// value: the report names each slot, and its error says how to store
    /// them.
    pub(crate) fn needs_secrets(
        identity: impl Into<String>,
        transport: McpTransportSummary,
        missing: Vec<McpSecretSlot>,
    ) -> Self {
        let identity = identity.into();
        let error = McpServerError::new(&format!(
            "needs stored secret {}; store each with `rho mcp secret set {identity} <name>`",
            missing
                .iter()
                .map(|slot| format!("`{}`", slot.name))
                .collect::<Vec<_>>()
                .join(", ")
        ));
        Self {
            identity,
            transport: Some(transport),
            state: McpServerState::NeedsSecrets { error, missing },
        }
    }

    /// A server not started because it signs in with OAuth and no stored
    /// tokens let it connect.
    pub(crate) fn needs_login(
        identity: impl Into<String>,
        transport: McpTransportSummary,
        error: impl AsRef<str>,
    ) -> Self {
        Self {
            identity: identity.into(),
            transport: Some(transport),
            state: McpServerState::NeedsLogin {
                error: McpServerError::new(error.as_ref()),
            },
        }
    }

    pub(crate) fn failed(
        identity: impl Into<String>,
        transport: McpTransportSummary,
        error: impl AsRef<str>,
    ) -> Self {
        Self {
            identity: identity.into(),
            transport: Some(transport),
            state: McpServerState::Failed {
                error: McpServerError::new(error.as_ref()),
            },
        }
    }

    pub(crate) fn connected(report: ConnectedServerReport) -> Self {
        let ConnectedServerReport {
            identity,
            transport,
            tools,
            instructions,
            live,
            filtered_out_count,
            collision_skipped_count,
        } = report;
        Self {
            identity,
            transport: Some(transport),
            state: McpServerState::Connected {
                tools,
                instructions,
                live,
                filtered_out_count,
                collision_skipped_count,
            },
        }
    }

    pub(crate) const fn status(&self) -> McpServerStatus {
        self.state.status()
    }

    pub(crate) const fn enabled(&self) -> bool {
        self.state.enabled()
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.state.error()
    }

    /// How its start ended, as `rho/mcp/list` shows it; `None` while it is
    /// starting and for a server no session starts as configured: disabled,
    /// invalid, or not loaded.
    pub(crate) fn seen_outcome(&self) -> Option<McpSeenOutcome> {
        match &self.state {
            McpServerState::Connected { tools, .. } => Some(McpSeenOutcome::Connected {
                tool_count: tools.len() as u64,
            }),
            McpServerState::Failed { error } => Some(McpSeenOutcome::Failed {
                error: error.0.clone(),
            }),
            McpServerState::TimedOut { limit_secs, .. } => Some(McpSeenOutcome::TimedOut {
                limit_secs: *limit_secs,
            }),
            McpServerState::NeedsSecrets { missing, .. } => Some(McpSeenOutcome::NeedsSecret {
                missing: missing.clone(),
            }),
            McpServerState::NeedsLogin { .. } => Some(McpSeenOutcome::NeedsLogin),
            McpServerState::Connecting
            | McpServerState::Disabled
            | McpServerState::InvalidConfig { .. }
            | McpServerState::NotLoaded => None,
        }
    }

    /// The stored secrets it waits for, each with where it goes; empty
    /// unless its status is `NeedsSecret`.
    pub(crate) fn missing_secrets(&self) -> &[McpSecretSlot] {
        self.state.missing_secrets()
    }

    pub(crate) fn tools(&self) -> &[McpToolReport] {
        self.state.tools()
    }

    pub(crate) fn tool_count(&self) -> usize {
        self.tools().len()
    }

    pub(crate) const fn filtered_out_count(&self) -> usize {
        self.state.filtered_out_count()
    }

    pub(crate) const fn collision_skipped_count(&self) -> usize {
        self.state.collision_skipped_count()
    }

    /// Server-authored guidance from `initialize`, for the system prompt.
    pub(crate) fn instructions(&self) -> Option<&str> {
        self.state.instructions()
    }

    pub(crate) fn live(&self) -> LiveServerFacts {
        self.state.live()
    }

    pub(crate) fn detail_text(&self) -> String {
        let mut lines = vec![self
            .transport
            .as_ref()
            .map(|transport| {
                format!(
                    "{} · {}",
                    transport.kind_label(),
                    transport.endpoint_summary()
                )
            })
            .unwrap_or_else(|| "transport unavailable".into())];
        if let Some(error) = self.error() {
            lines.push(format!("error: {error}"));
        }
        match self.status() {
            McpServerStatus::Connected if self.tools().is_empty() => {
                lines.push("connected with no exported tools".into());
            }
            McpServerStatus::Connected => {
                let names = self
                    .tools()
                    .iter()
                    .map(|tool| tool.exported_name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                lines.push(format!("{} tool(s): {names}", self.tool_count()));
            }
            McpServerStatus::Connecting => {
                lines.push("connecting".into());
            }
            McpServerStatus::Disabled => lines.push("enabled = false".into()),
            McpServerStatus::NotLoaded => {
                lines.push("configured but not loaded in this session".into());
            }
            McpServerStatus::InvalidConfig
            | McpServerStatus::Failed
            | McpServerStatus::TimedOut
            | McpServerStatus::NeedsSecret
            | McpServerStatus::NeedsLogin => {}
        }
        if self.filtered_out_count() > 0 {
            lines.push(format!(
                "filtered out {} tool(s) by allow/deny",
                self.filtered_out_count()
            ));
        }
        if self.collision_skipped_count() > 0 {
            lines.push(format!(
                "skipped {} colliding tool name(s)",
                self.collision_skipped_count()
            ));
        }
        lines.extend(live_lines(&self.live()));
        lines.join("\n")
    }
}

/// Inventory lines for changes a server made after startup. An added tool
/// joins the session's tools only when the server restarts, so it is
/// reported rather than exposed.
fn live_lines(live: &LiveServerFacts) -> Vec<String> {
    let mut lines = Vec::new();
    if !live.added_tools.is_empty() {
        lines.push(format!(
            "added {} tool(s) after startup; /mcp reload restarts it to list its tools again: {}",
            live.added_tools.len(),
            live.added_tools.join(", ")
        ));
    }
    if !live.removed_tools.is_empty() {
        lines.push(format!(
            "withdrew {} tool(s): {}",
            live.removed_tools.len(),
            live.removed_tools.join(", ")
        ));
    }
    if let Some(reason) = &live.unreachable {
        lines.push(format!("last keepalive ping failed: {reason}"));
    }
    lines
}

/// Server counts of one session, from its own report or, for a daemon
/// session, the inventory the daemon sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct McpSessionSummary {
    pub(crate) mode: McpLoadMode,
    pub(crate) configured: bool,
    pub(crate) connected: usize,
    pub(crate) connecting: usize,
    pub(crate) problems: usize,
    pub(crate) enabled: usize,
    pub(crate) exported_tools: usize,
}

impl McpSessionSummary {
    fn empty(mode: McpLoadMode) -> Self {
        Self {
            mode,
            configured: false,
            connected: 0,
            connecting: 0,
            problems: 0,
            enabled: 0,
            exported_tools: 0,
        }
    }

    fn count(&mut self, enabled: bool, tool_count: usize, status: McpServerStatus) {
        self.configured = true;
        self.enabled += usize::from(enabled);
        self.exported_tools += tool_count;
        match status {
            McpServerStatus::Connected => self.connected += 1,
            McpServerStatus::Connecting => self.connecting += 1,
            McpServerStatus::InvalidConfig
            | McpServerStatus::Failed
            | McpServerStatus::TimedOut
            | McpServerStatus::NeedsSecret
            | McpServerStatus::NeedsLogin => {
                self.problems += 1;
            }
            McpServerStatus::Disabled | McpServerStatus::NotLoaded => {}
        }
    }

    /// Summarizes a daemon session's inventory. `None` when the daemon
    /// sends a mode this client does not know.
    pub(crate) fn of_inventory(inventory: &SessionMcpInventoryAnswer) -> Option<Self> {
        let mode = match inventory.mode {
            SessionMcpMode::Native => McpLoadMode::Native,
            SessionMcpMode::UnsupportedAgent => McpLoadMode::UnsupportedAgent,
            SessionMcpMode::ToolsDisabled => McpLoadMode::ToolsDisabled,
            _ => return None,
        };
        let mut summary = Self::empty(mode);
        for SessionMcpServerAnswer { server, .. } in &inventory.servers {
            let status = match server.status {
                SessionMcpStatus::Connected => McpServerStatus::Connected,
                SessionMcpStatus::Connecting => McpServerStatus::Connecting,
                SessionMcpStatus::Disabled => McpServerStatus::Disabled,
                SessionMcpStatus::InvalidConfig => McpServerStatus::InvalidConfig,
                SessionMcpStatus::Failed => McpServerStatus::Failed,
                SessionMcpStatus::TimedOut => McpServerStatus::TimedOut,
                SessionMcpStatus::NotLoaded => McpServerStatus::NotLoaded,
                SessionMcpStatus::NeedsSecret => McpServerStatus::NeedsSecret,
                SessionMcpStatus::NeedsLogin => McpServerStatus::NeedsLogin,
                // A status a newer daemon sends counts as a problem, as in
                // `/mcp`, so the row points there.
                _ => McpServerStatus::Failed,
            };
            let tool_count = usize::try_from(server.tool_count).unwrap_or(usize::MAX);
            summary.count(server.enabled, tool_count, status);
        }
        Some(summary)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct McpSessionReport {
    pub(crate) mode: McpLoadMode,
    pub(crate) servers: Vec<McpServerReport>,
}

impl McpSessionReport {
    pub(crate) fn from_config_connecting(config: &McpConfig) -> Self {
        let mut servers = config
            .invalid_servers
            .iter()
            .map(|invalid| McpServerReport::invalid(&invalid.identity, &invalid.error))
            .chain(
                config
                    .servers
                    .iter()
                    .map(|(identity, server)| McpServerReport::connecting(identity, server)),
            )
            .collect::<Vec<_>>();
        servers.sort_by(|left, right| left.identity.cmp(&right.identity));
        Self {
            mode: McpLoadMode::Native,
            servers,
        }
    }

    /// Mark every still-connecting server as failed. Used when the deferred
    /// connect never reports back, so `/mcp` says what happened instead of
    /// showing `connecting` for the rest of the session.
    pub(crate) fn fail_connecting(&mut self, error: &str) {
        for server in &mut self.servers {
            if matches!(server.state, McpServerState::Connecting) {
                server.state = McpServerState::Failed {
                    error: McpServerError::new(error),
                };
            }
        }
    }

    pub(crate) fn from_config_unloaded(config: &McpConfig, mode: McpLoadMode) -> Self {
        let mut servers = config
            .invalid_servers
            .iter()
            .map(|invalid| McpServerReport::invalid(&invalid.identity, &invalid.error))
            .chain(
                config
                    .servers
                    .iter()
                    .map(|(identity, server)| McpServerReport::not_loaded(identity, server)),
            )
            .collect::<Vec<_>>();
        servers.sort_by(|left, right| left.identity.cmp(&right.identity));
        Self { mode, servers }
    }

    /// Every exported name a connected server registered, mapped to the
    /// server and remote tool it calls.
    pub(crate) fn tool_names(&self) -> McpToolNames {
        self.servers
            .iter()
            .flat_map(|server| {
                server.tools().iter().map(|tool| {
                    let identity = McpToolIdentity {
                        server: server.identity.clone(),
                        tool: tool.remote_name.clone(),
                    };
                    (tool.exported_name.clone(), identity)
                })
            })
            .collect()
    }

    pub(crate) fn find(&self, identity: &str) -> Option<&McpServerReport> {
        self.servers
            .iter()
            .find(|server| server.identity == identity)
    }

    pub(crate) fn summary(&self) -> McpSessionSummary {
        let mut summary = McpSessionSummary::empty(self.mode);
        for server in &self.servers {
            summary.count(server.enabled(), server.tool_count(), server.status());
        }
        summary
    }
}

#[cfg(test)]
#[path = "report_tests.rs"]
mod tests;
