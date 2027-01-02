//! The connection handshake and the daemon's own status, stop, and restart.

use std::{collections::BTreeSet, path::PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    compression_switch::Switch, BuildId, BuildSkew, CredentialStoreStatus, ProtocolVersion,
};

/// Handshake. Must be the first request on every connection.
pub const HELLO: &str = "rho/hello";
/// Report the daemon's identity, uptime, and load.
pub const DAEMON_STATUS: &str = "rho/daemon/status";
/// Acknowledge, then shut the daemon down gracefully.
pub const DAEMON_STOP: &str = "rho/daemon/stop";
/// Acknowledge, then re-execute the daemon in place, interrupting the turns
/// under way.
pub const DAEMON_RESTART: &str = "rho/daemon/restart";
/// Acknowledge, then stop the daemon for a client that has another daemon
/// take its place, as [`DAEMON_STOP`] does but telling every client
/// [`super::DaemonEnding::Replace`].
pub const DAEMON_REPLACE: &str = "rho/daemon/replace";

/// Who is connecting. Logged by the daemon; never used for authorization,
/// which goes by [`ClientRole`] and [`ClientCapability`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClientInfo {
    /// Frontend name, for example `rho-cli` or `rho-ui`.
    pub name: String,
    /// Frontend version.
    pub version: String,
}

/// What a connection is for, which bounds the capabilities it may declare.
/// The daemon reads it, so it has no `Unknown`: a role this daemon does not
/// know is [`crate::ErrorCode::InvalidParams`].
///
/// A role is declared, not proven: the socket is private to the daemon's
/// user, and any process of that user may declare any role. It keeps a
/// well-behaved client to its part, so an agent's session-control client
/// cannot answer the approvals of the sessions it drives; it is not a
/// sandbox for a process that can open the socket itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClientRole {
    /// A person's frontend, such as the terminal UI, `rho attach`, an ACP
    /// host's `rho acp`, or a `rho` command. It may declare any capability.
    Frontend,
    /// An agent's session control: `rho mcp serve` and the `sessions` tool,
    /// which start, prompt, and watch sessions for a model. It may not
    /// declare [`ClientCapability::Answer`]: a turn that asks waits for a
    /// person.
    Agent,
}

/// Something a connection declares it does, which the daemon then lets it
/// do. A method that needs a capability the connection did not declare is
/// refused with [`crate::ErrorCode::CapabilityRequired`]. The daemon reads
/// it, so it has no `Unknown`.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ClientCapability {
    /// Answer a session's open requests, its approvals and questions, and
    /// hold their timeouts: [`super::SESSION_ANSWER`] and
    /// [`super::SESSION_HOLD`]. Acting on a surface it shows needs it too:
    /// [`super::SESSION_SURFACE_ACTION`], and so does writing a config
    /// table, which can send a provider's saved key to a new `base_url`:
    /// [`super::CONFIG_TABLE_SET`].
    Answer,
}

/// What a client says of itself in [`HELLO`]: who it is, what it is for,
/// and what it does.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClientHello {
    pub client: ClientInfo,
    pub role: ClientRole,
    pub capabilities: BTreeSet<ClientCapability>,
    /// The codecs this client reads the daemon's messages in, preferred
    /// first ([`HelloParams::compression`]).
    pub compression: Vec<super::Compression>,
    /// Asks for the daemon's machine in the answer
    /// ([`HelloParams::host_info`]).
    pub host_info: bool,
    /// Says this client knows the daemon's setting that trusts projects'
    /// hooks ([`HelloParams::hooks_setting`]).
    pub hooks_setting: bool,
}

impl ClientHello {
    /// A person's frontend that answers their sessions' requests.
    pub fn frontend(client: ClientInfo) -> Self {
        Self::new(
            client,
            ClientRole::Frontend,
            BTreeSet::from([ClientCapability::Answer]),
        )
    }

    /// A person's command that answers no session's requests, such as
    /// `rho daemon status`.
    pub fn command(client: ClientInfo) -> Self {
        Self::new(client, ClientRole::Frontend, BTreeSet::new())
    }

    /// An agent's session control.
    pub fn agent(client: ClientInfo) -> Self {
        Self::new(client, ClientRole::Agent, BTreeSet::new())
    }
    fn new(client: ClientInfo, role: ClientRole, capabilities: BTreeSet<ClientCapability>) -> Self {
        Self {
            client,
            role,
            capabilities,
            compression: Vec::new(),
            host_info: false,
            hooks_setting: false,
        }
    }

    /// Asks the daemon to compress what it sends, for a slow link such as
    /// a remote daemon's; on a local socket it costs CPU and saves nothing.
    /// Asks nothing when [`crate::COMPRESSION_ENV`] is `off`, which a
    /// browser cannot set. A client over a message-framed transport must
    /// then pass the daemon's binary frames on
    /// ([`crate::FrameSender::send_binary`]).
    pub fn compressed(mut self) -> Self {
        self.compression = match Switch::from_env() {
            Switch::On => vec![super::Compression::Zstd],
            Switch::Off => Vec::new(),
        };
        self
    }

    /// Asks for the daemon's machine in the answer ([`Self::host_info`]).
    pub fn with_host_info(mut self) -> Self {
        self.host_info = true;
        self
    }

    /// Says this client knows the daemon's setting that trusts projects'
    /// hooks ([`Self::hooks_setting`]).
    pub fn with_hooks_setting(mut self) -> Self {
        self.hooks_setting = true;
        self
    }
}

/// Params of [`HELLO`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HelloParams {
    /// The protocol the client speaks.
    pub protocol: ProtocolVersion,
    pub client: ClientInfo,
    /// What the connection is for. It holds for the connection's life.
    pub role: ClientRole,
    /// What the connection does, each of which its role must allow; one it
    /// does not is [`crate::ErrorCode::InvalidParams`], and the hello is
    /// refused.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub capabilities: BTreeSet<ClientCapability>,
    /// Which wire the client speaks. One other than the daemon's gets
    /// [`HelloResponse::skew`]. A client not built from `rho-protocol` has
    /// no build id, sends none, and hears nothing about builds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<BuildId>,
    /// The codecs the client reads the daemon's messages in, the one it
    /// prefers first, for the daemon to compress what it sends after its
    /// answer. The daemon picks one or none, and says which in
    /// [`HelloResponse::compression`]; empty, or from a daemon that
    /// predates compression, nothing is compressed. A daemon may decline,
    /// as past its cap of compressed connections, and logs why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compression: Vec<super::Compression>,
    /// Asks the daemon to answer with what [`super::HOST_INFO`] would, as
    /// [`HelloResponse::host_info`], saving that round trip. Only a person's
    /// frontend that declares [`super::ClientCapability::Answer`] gets it; the
    /// answer waits for it as long as [`super::HOST_INFO`] would, holding up
    /// what the client sent after the hello.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub host_info: bool,
    /// The client knows the daemon's setting that trusts projects' hooks
    /// (`behavior.trust_project_hooks`): a request of its whose
    /// `environment` leaves out `RHO_TRUST_PROJECT_HOOKS`, or has it empty,
    /// goes by that setting. From any other client such a request trusts no
    /// project's hooks, as its own switch for them may be off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hooks_setting: bool,
    /// The bridge device whose token opened the connection: the name of
    /// the token the bridge authenticated the WebSocket
    /// with, which the bridge sets on every hello it relays, replacing any
    /// the client sent. A client sends none itself.
    ///
    /// The daemon cannot tell the bridge's connection from another of the
    /// same user's processes, so it trusts this only as far as it trusts
    /// that user: it marks the caller's own device
    /// ([`crate::Caller::bridge_device`]), which decides only which device
    /// a call acting for the caller's own device acts for, such as a push
    /// registration ([`crate::DEVICE_PUSH_REGISTER`]), and grants nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_device: Option<String>,
    /// Which pairing of [`Self::bridge_device`] the token is from, which
    /// the bridge sets beside it: a device paired again under the same name
    /// is another one. A client sends none itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_generation: Option<String>,
    /// The linked machine whose token opened the connection, by its
    /// daemon's id and the name this machine calls it: the bridge sets it
    /// on every hello it relays for such a token, with the role `agent`
    /// and no capabilities, replacing whatever the client sent, and
    /// removes it from every other. A client sends none itself.
    ///
    /// Trusted as [`Self::bridge_device`] is. It only narrows: such a
    /// connection may only control sessions, within what this machine lets
    /// that machine do ([`crate::Caller::bridge_peer`]). A hello that
    /// carries one the daemon cannot read, or with another role or a
    /// capability, is [`crate::ErrorCode::InvalidParams`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_peer: Option<super::DaemonIdentity>,
}

impl From<ClientHello> for HelloParams {
    /// The hello of a client built from this crate.
    fn from(hello: ClientHello) -> Self {
        let ClientHello {
            client,
            role,
            capabilities,
            compression,
            host_info,
            hooks_setting,
        } = hello;
        Self {
            protocol: crate::PROTOCOL_VERSION,
            client,
            role,
            capabilities,
            build: Some(BuildId::of_this_crate()),
            compression,
            host_info,
            hooks_setting,
            bridge_device: None,
            bridge_generation: None,
            bridge_peer: None,
        }
    }
}

/// The running daemon process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DaemonInfo {
    /// The daemon's rho version.
    pub version: String,
    pub pid: u32,
    /// Which wire the daemon speaks.
    pub build: BuildId,
}

/// Result of [`HELLO`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HelloResponse {
    /// The protocol the daemon speaks, which is compatible with the
    /// client's.
    pub protocol: ProtocolVersion,
    pub daemon: DaemonInfo,
    /// Set when the hello named another build than the daemon's: requests
    /// may fail, and this says what restarting the daemon would cost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skew: Option<BuildSkew>,
    /// Sessions here can have a browser ([`super::BROWSER_WATCH`]): this rho
    /// is built with one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub browser: bool,
    /// Push is set up on the machine, so it sends notifications to the
    /// devices registered with [`super::DEVICE_PUSH_REGISTER`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub push: bool,
    /// How the daemon compresses every message it sends after this answer,
    /// one the hello offered ([`HelloParams::compression`]); absent,
    /// it sends them as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<super::Compression>,
    /// What [`super::HOST_INFO`] answers, when the hello asked for it
    /// ([`HelloParams::host_info`]) and may make host calls. Absent
    /// otherwise, from a daemon that predates it, or when the machine could
    /// not be read: then ask [`super::HOST_INFO`], which says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_info: Option<super::HostInfo>,
    /// Which daemon answered: its stable id and its machine's name. Absent
    /// from a daemon that predates it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): require the identity of Service::identity, HelloResponse and DaemonStatus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<super::DaemonIdentity>,
}

impl HelloResponse {
    /// The answer of `daemon`, which has neither a browser nor push, and
    /// compresses nothing.
    pub fn new(daemon: DaemonInfo) -> Self {
        Self {
            protocol: crate::PROTOCOL_VERSION,
            daemon,
            skew: None,
            browser: false,
            push: false,
            compression: None,
            host_info: None,
            identity: None,
        }
    }
}

/// Params of [`DAEMON_STATUS`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StatusParams {}

/// Result of [`DAEMON_STATUS`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonStatus {
    pub pid: u32,
    /// The daemon's rho version.
    pub version: String,
    pub protocol: ProtocolVersion,
    /// Unix time, in seconds, when the daemon started.
    pub started_at: u64,
    pub uptime_secs: u64,
    /// Jobs with a turn in progress: [`crate::JobState::Running`] or
    /// [`crate::JobState::WaitingForInput`].
    pub jobs: u64,
    /// How many things stopping or restarting the daemon would interrupt:
    /// the jobs counted in `jobs`, logins, runtime installs
    /// ([`super::RUNTIME_INSTALL`]) and guest pack installs
    /// ([`super::GUEST_INSTALL`]) under way, sessions being opened, and
    /// sessions with work of their own, such as a background process. Zero
    /// is what the daemon waits for before it upgrades in place.
    pub in_progress: u64,
    /// The socket the daemon listens on.
    pub socket: PathBuf,
    /// The credential store the daemon keeps provider credentials in, what
    /// chose it, and whether the daemon can reach it.
    pub credential_store: CredentialStoreStatus,
    /// Set once the daemon's executable was replaced: the daemon re-executes
    /// the new one in place as soon as nothing would be cut short.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade: Option<PendingUpgrade>,
    /// How many other connections the daemon accepted a hello from and
    /// that have not left, the asking one not counted: the clients a stop
    /// or restart would disconnect, as [`crate::RestartCost::clients`] counts
    /// them. Absent from a daemon that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clients: Option<u64>,
    /// Which daemon answered, as [`HelloResponse::identity`] says. Absent from
    /// a daemon that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<super::DaemonIdentity>,
    /// Where the daemon itself listens for other machines. Absent from a
    /// daemon that was not set to, whose bridge and MCP server, if any, are
    /// processes of their own, and from one that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<super::NetworkStatus>,
    /// Whether a service starts the daemon again after a reboot or a stop.
    /// Absent where the daemon can't tell, as for a service a person wrote or
    /// one that keeps another rho home's daemon running, and from a daemon
    /// that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<ServiceState>,
}

/// The service `rho daemon service on` installs, which keeps the daemon
/// running. That command puts every state but [`Self::On`] right.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ServiceState {
    /// It starts the daemon at login or boot, and again within a minute of a
    /// stop.
    On,
    /// There is none, or it is disabled: the daemon runs until it stops, and
    /// starts once a client on its machine needs it.
    Off,
    /// It starts a rho that is gone, as after an update that installed rho
    /// at another path.
    ProgramGone,
    /// An earlier rho's, which runs that rho's bridge and not the daemon.
    EarlierBridge,
    /// A state a newer daemon sends that this crate does not know: show
    /// nothing.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl DaemonStatus {
    /// An idle daemon of rho `version`, started now, in process `pid`.
    pub fn new(
        pid: u32,
        version: impl Into<String>,
        socket: impl Into<PathBuf>,
        credential_store: CredentialStoreStatus,
    ) -> Self {
        Self {
            pid,
            version: version.into(),
            protocol: crate::PROTOCOL_VERSION,
            started_at: 0,
            uptime_secs: 0,
            jobs: 0,
            in_progress: 0,
            socket: socket.into(),
            credential_store,
            upgrade: None,
            clients: None,
            identity: None,
            network: None,
            service: None,
        }
    }
}

/// A replaced executable the daemon re-executes once it is idle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PendingUpgrade {
    /// The rho version the replacement reports.
    pub version: String,
    /// How many things the upgrade waits for, counted as
    /// [`DaemonStatus::in_progress`] counts them.
    pub waiting_for: u64,
}

/// Params of [`DAEMON_STOP`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StopParams {}

/// Result of [`DAEMON_STOP`]: the daemon has begun shutting down. It finishes
/// in-flight responses, closes connections, each told
/// [`super::DaemonEnding::Stop`] ([`super::DAEMON_STOPPING`]), interrupts running turns,
/// and exits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StopResponse {}

/// Params of [`DAEMON_RESTART`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RestartParams {}

/// Result of [`DAEMON_RESTART`]: the daemon has begun restarting. It detaches
/// every attached client as [`crate::DetachReason::Restarting`], finishes
/// in-flight responses, closes connections, each told how it restarts
/// ([`super::DAEMON_STOPPING`]), records the turns it interrupts
/// as interrupted, and re-executes its executable as the same process. A
/// client that connects meanwhile waits until the restarted daemon answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RestartResponse {}

/// Params of [`DAEMON_REPLACE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ReplaceParams {}

/// Result of [`DAEMON_REPLACE`]: the daemon has begun stopping, as for
/// [`DAEMON_STOP`], telling each connection [`super::DaemonEnding::Replace`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ReplaceResponse {}
