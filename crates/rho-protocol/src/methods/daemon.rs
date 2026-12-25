//! The connection handshake and the daemon's own status, stop, and restart.

use std::{collections::BTreeSet, path::PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{BuildId, BuildSkew, CredentialStoreStatus, ProtocolVersion};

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
/// [`DaemonEnding::Replace`].
pub const DAEMON_REPLACE: &str = "rho/daemon/replace";
/// Notification: the daemon is closing every connection, and what it does
/// next ([`DaemonStoppingParams`]). A daemon that names
/// [`DaemonFeature::StoppingNotice`] sends it on every connection whose
/// hello it accepted.
pub const DAEMON_STOPPING: &str = "rho/daemon/stopping";

/// How long a client told [`DaemonEnding::Restart`] or
/// [`DaemonEnding::Upgrade`] keeps trying to connect again, without
/// starting a daemon, in seconds. After [`DaemonEnding::Replace`] it waits
/// as long, and may then start one. The number belongs to the version of
/// this crate a client is built with, not to the daemon it talks to.
//
// The measurements behind it are at `DAEMON_RESTART_TIMEOUT` in rho's
// `daemon/client.rs`; docs/protocol.md repeats the number.
pub const DAEMON_RESTART_TIMEOUT_SECS: u64 = 20;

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
pub struct ClientHello {
    pub client: ClientInfo,
    pub role: ClientRole,
    pub capabilities: BTreeSet<ClientCapability>,
}

impl ClientHello {
    /// A person's frontend that answers their sessions' requests.
    pub fn frontend(client: ClientInfo) -> Self {
        Self {
            client,
            role: ClientRole::Frontend,
            capabilities: BTreeSet::from([ClientCapability::Answer]),
        }
    }

    /// A person's command that answers no session's requests, such as
    /// `rho daemon status`.
    pub fn command(client: ClientInfo) -> Self {
        Self {
            client,
            role: ClientRole::Frontend,
            capabilities: BTreeSet::new(),
        }
    }

    /// An agent's session control.
    pub fn agent(client: ClientInfo) -> Self {
        Self {
            client,
            role: ClientRole::Agent,
            capabilities: BTreeSet::new(),
        }
    }
}

/// Params of [`HELLO`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
pub struct HelloResponse {
    /// The protocol the daemon speaks, which is compatible with the
    /// client's.
    pub protocol: ProtocolVersion,
    pub daemon: DaemonInfo,
    /// Set when the hello named another build than the daemon's: requests
    /// may fail, and this says what restarting the daemon would cost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skew: Option<BuildSkew>,
}

/// What a [`HELLO`] answer carries: [`HelloResponse`], flat, and what that
/// struct cannot take in a protocol minor. A client that reads only
/// [`HelloResponse`] ignores the rest; [`crate::Client::daemon_features`]
/// names what the daemon it connected to said.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add features, compression, host_info and a required identity to HelloResponse and remove HelloAnswer, HelloAnswered, Client::daemon_features, Client::host_info and Client::daemon_identity.
///
/// `HelloResponse` has only public fields and is not `#[non_exhaustive]`,
/// so a field is a major change. Until then the schema publishes
/// [`HELLO`]'s result as this type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct HelloAnswer {
    #[serde(flatten)]
    pub response: HelloResponse,
    /// What the daemon does that one of an earlier release may not; a
    /// client relies on one only once the daemon names it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub features: BTreeSet<DaemonFeature>,
    /// How the daemon compresses every message it sends after this answer,
    /// one the hello offered ([`super::HelloQuery::compression`]); absent,
    /// it sends them as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<super::Compression>,
    /// What [`super::HOST_INFO`] answers, when the hello asked for it
    /// ([`super::HelloQuery::host_info`]) and may make host calls. Absent
    /// otherwise, from a daemon that predates it, or when the machine could
    /// not be read: then ask [`super::HOST_INFO`], which says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_info: Option<super::HostInfo>,
    /// Which daemon answered: its stable id and its machine's name. Absent
    /// from a daemon that predates it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add features, compression, host_info and a required identity to HelloResponse and remove HelloAnswer, HelloAnswered, Client::daemon_features, Client::host_info and Client::daemon_identity.
    ///
    /// [`HelloResponse`] cannot take a field in a minor, and its `daemon`
    /// key is the process ([`DaemonInfo`]), so the identity travels here,
    /// optional, until then. [`crate::serve_connection`] fills it from
    /// [`crate::Service::identity`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<super::DaemonIdentity>,
}

impl HelloAnswer {
    /// `response`, from a daemon that does `features`, compressing nothing.
    pub fn new(response: HelloResponse, features: BTreeSet<DaemonFeature>) -> Self {
        Self {
            response,
            features,
            compression: None,
            host_info: None,
            identity: None,
        }
    }

    /// Compresses what follows the answer with `compression`.
    pub fn with_compression(mut self, compression: super::Compression) -> Self {
        self.compression = Some(compression);
        self
    }
}

/// Something a daemon does that one of an earlier release may not, which it
/// names in [`HelloAnswer::features`]. Later releases may add features.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DaemonFeature {
    /// Serves the guest management methods. Check [`super::GUEST_STATUS`] for pack readiness.
    GuestHost,
    /// It knows a [`super::SessionPromptParams::idempotency_key`] for as
    /// long as the prompt's message is saved, and answers a prompt sent
    /// again with its key with [`super::SessionPromptAnswer::sent_again`]
    /// set and the first prompt's message, and it serves
    /// [`super::SESSION_PROMPT_SENT`]. An earlier daemon knows only the
    /// latest turn's key, and answers a prompt sent again as one that
    /// started that turn.
    PromptRetries,
    /// It applies a [`super::SessionSetup::system_prompt`]. An earlier
    /// daemon ignores the field, so a client sends one only to a daemon
    /// that names this.
    SystemPrompts,
    /// It sends [`DAEMON_STOPPING`] on every connection whose hello it
    /// accepted before it closes them for a stop, a restart, or an upgrade,
    /// so a connection it closes while its client still sends and reads,
    /// without one, ended some other way, as by a crash. It also serves
    /// [`DAEMON_REPLACE`]. An earlier daemon closes connections without
    /// saying why, and answers [`DAEMON_REPLACE`] with
    /// [`crate::ErrorCode::MethodNotFound`].
    StoppingNotice,
    /// It reads [`super::JobListQuery`] for [`super::JOB_LIST`]: it follows
    /// the list with [`super::JOB_CHANGED`] and leaves finished jobs out as
    /// asked. An earlier daemon ignores both fields and answers every job
    /// once, so a client polls it instead.
    JobChanges,
    /// It opens a new session on its [`super::SessionSetup::model`]. An
    /// earlier daemon ignores the field and opens the session on the
    /// conversation model, so a client sends the model as a
    /// [`super::SessionChange::Model`] with `setup` after the open instead.
    SetupModels,
    /// It has a browser: it serves the `rho/browser/*` methods, such as
    /// [`super::BROWSER_WATCH`], and gives its sessions the browser tools.
    /// A daemon built without one, like a daemon before 3.10, never names
    /// it, and answers those methods with
    /// [`crate::ErrorCode::MethodNotFound`].
    Browser,
    /// It serves [`super::HOST_INFO`] and the streams host calls open
    /// ([`super::HOST_STREAM_READ`], [`super::HOST_STREAM_CLOSE`]) to a connection
    /// that declared [`ClientCapability::Answer`]. A daemon that does not
    /// name it answers [`super::HOST_INFO`] with
    /// [`crate::ErrorCode::MethodNotFound`] and opens no stream.
    Host,
    /// It serves the `rho/fs/*` host calls, such as [`super::FS_READ`]. A
    /// daemon that does not name it answers them with
    /// [`crate::ErrorCode::MethodNotFound`].
    HostFs,
    /// It marks where a session's saved conversation stands in its stream
    /// ([`super::SessionEventEnvelope::after_entry`]) and resumes an attach
    /// or observe from such an entry
    /// ([`super::SessionAttachQuery::after_entry`]). An earlier daemon
    /// stamps no event and ignores the field.
    EntryCursors,
    /// It bounds a reset to the newest saved entries
    /// ([`super::SessionAttachQuery::window`]) and serves
    /// [`super::SESSION_HISTORY`]. An earlier daemon ignores the field,
    /// replays whole, and answers [`super::SESSION_HISTORY`] with
    /// [`crate::ErrorCode::MethodNotFound`].
    ReplayWindows,
    /// It leaves the large tool output a subscription or history page asks
    /// it to out of the events ([`super::ToolOutputDeferral`]) and serves
    /// [`super::SESSION_TOOL_OUTPUT`]. An earlier daemon ignores the field,
    /// sends every item whole, and answers [`super::SESSION_TOOL_OUTPUT`]
    /// with [`crate::ErrorCode::MethodNotFound`].
    DeferredToolOutput,
    /// It reads [`super::SessionSteerQuery`] for [`super::SESSION_STEER`]:
    /// a steer's attachments join its text in the user message, or the
    /// steer is refused as a prompt with them would be. An earlier daemon
    /// ignores the field and steers with the text alone, or refuses the
    /// steer with [`crate::ErrorCode::InvalidParams`], so a client sends
    /// attachments only to a daemon that names this.
    SteerAttachments,
    /// It takes [`super::SessionChange::StartedSessionRuntime`] and reports
    /// [`super::StartedSessionDefaults::runtime`]. An earlier daemon refuses
    /// the change as [`crate::ErrorCode::InvalidParams`] and starts every
    /// session a `new` names no runtime for on rho's own loop.
    StartedSessionRuntimes,
    /// It serves the `rho/git/*` host calls, such as [`super::GIT_DIFF`]. A
    /// daemon that does not name it answers them with
    /// [`crate::ErrorCode::MethodNotFound`].
    HostGit,
    /// It serves [`super::DAEMON_UPDATE`] and
    /// [`super::DAEMON_UPDATE_RESULT`] to a connection that declared
    /// [`ClientCapability::Answer`], also one whose hello it refused for its
    /// version ([`crate::RefusedConnection`]). A daemon that does not name
    /// it answers them with [`crate::ErrorCode::MethodNotFound`].
    DaemonUpdate,
    /// It serves the first `rho/forge/*` host calls: [`super::FORGE_STATUS`],
    /// [`super::FORGE_PULL_REQUEST_ACT`] and [`super::FORGE_FETCH`]. A daemon that does not name it answers them
    /// with [`crate::ErrorCode::MethodNotFound`].
    HostForge,
    /// It marks a question it gave the session that started the asking
    /// one, which may answer it, with [`super::InputRequest::told_starter`].
    /// An earlier daemon leaves every request a person's.
    ToldStarter,
    /// It names the session that holds a question with
    /// [`super::InputRequest::held_by`], passes a question up from a holder
    /// that reports to its starter to that starter, lets the holder answer
    /// it, and tells each move with
    /// [`super::SessionEvent::InputHolderChanged`]. An earlier daemon sets
    /// only [`super::InputRequest::told_starter`], and tells no event when
    /// a question returns to the person.
    HeldQuestions,
    /// It serves [`super::DAEMON_UPDATE_CHECK`] to a connection that
    /// declared [`ClientCapability::Answer`], also one whose hello it
    /// refused for its version, where [`crate::RefusedConnection`] says so.
    /// A daemon that does not name it answers it with
    /// [`crate::ErrorCode::MethodNotFound`], or, on a refused connection,
    /// [`crate::ErrorCode::HandshakeRequired`].
    DaemonUpdateCheck,
    /// It serves the `rho/host/shell/*` host calls, such as
    /// [`super::HOST_SHELL_OPEN`], and ends a shell's stream
    /// [`super::HostStreamEnd::Exited`] or [`super::HostStreamEnd::Signaled`].
    /// A daemon that does not name it answers [`super::HOST_SHELL_OPEN`]
    /// with [`crate::ErrorCode::MethodNotFound`], so no shell's input or
    /// resize reaches it.
    HostShell,
    /// It takes [`super::HostStreamReadParams::queue`]: a read of a host
    /// stream may wait behind another, and every read's answer says its
    /// [`super::HostStreamReadResponse::offset`]. An earlier daemon refuses
    /// a second read of a stream while one waits.
    HostStreamQueuedReads,
    /// It accepts session attachment batches via [`super::HOST_UPLOAD_BEGIN`].
    SessionUploads,
    /// Direct frontends can download saved transcripts via [`super::SESSION_EXPORT_BEGIN`].
    SessionExport,
    /// It serves [`super::HOST_SHELL_FOREGROUND`]. A daemon that does not
    /// name it answers it with [`crate::ErrorCode::MethodNotFound`].
    HostShellForeground,
    /// It serves the `rho/device/*` methods, such as [`super::DEVICE_PAIR`],
    /// to a connection that declared [`ClientCapability::Answer`]. A daemon
    /// that does not name it answers them with
    /// [`crate::ErrorCode::MethodNotFound`].
    Devices,
    /// Its `rho/device/*` act on the credential store the bridge reads its
    /// tokens from, as the bridge recorded it, so a revoke answers `revoked`
    /// only once the bridge no longer has the token. With no bridge's
    /// record, each is refused as [`crate::ErrorCode::BridgeNotSetUp`]. An
    /// earlier daemon acts on its own store, which may be another, as when
    /// the bridge's service sets `RHO_CREDENTIAL_STORE`: its revoke may
    /// answer `revoked` while the bridge still accepts the token.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): fold DevicesInBridgeStore into Devices, which then means the bridge's store.
    ///
    /// What [`Self::Devices`] means cannot change in a minor, so a client
    /// tells a daemon whose revoke it can trust by this name until then.
    DevicesInBridgeStore,
    /// It reads [`super::SessionPromptQuery::from`] and
    /// [`super::SessionSteerQuery::from`], and marks each user message
    /// another session sent, or rho wrote, with
    /// [`super::SessionEventEnvelope::origin`] and
    /// [`super::HistoryEvent::origin`], live and on replay. An earlier daemon
    /// ignores `from` and marks no message, so every user message looks like
    /// the person's.
    MessageOrigins,
    /// Push is set up on its machine, so it sends notifications to the
    /// devices that registered ([`super::DEVICE_PUSH_REGISTER`]): a client
    /// offers push only once the daemon names it. A daemon names it from
    /// the hello after push is set up, and no longer from the one after it
    /// is removed; nothing tells a connection already open. A daemon
    /// before this feature answers the push methods with
    /// [`crate::ErrorCode::MethodNotFound`], though it names
    /// [`DaemonFeature::Devices`].
    Push,
    /// It never gives an [`super::InputRequestId`] to two requests of one
    /// session, across the session's unloads and reloads and the daemon's
    /// restarts, so an answer to the id of a request no longer open, such
    /// as one a push notification carried, is refused as
    /// [`crate::ErrorCode::InputNotOpen`] rather than taken by a later
    /// request. It does not count the ids an earlier daemon gave before an
    /// upgrade, nor, across a restart, those of a session that a session
    /// saving nothing started. An earlier daemon numbers a session's requests from 0 each
    /// time it loads the session, so an id is unique only while the session
    /// stays loaded.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): state on InputRequestId that an id is never reused within its session, and remove DaemonFeature::UniqueInputIds.
    ///
    /// What an [`super::InputRequestId`] promises cannot change in a minor,
    /// so a client tells a daemon whose ids it can trust by this name until
    /// then.
    UniqueInputIds,
    /// It keeps each session's ended background work, across the session's
    /// unloads and its own restarts, and serves
    /// [`super::SESSION_BACKGROUND_ENDED`]. An earlier daemon lists a
    /// piece of work only until the session's model has its result, and
    /// answers the method with [`crate::ErrorCode::MethodNotFound`].
    EndedBackground,
    /// It keeps when each session's last turn ended and when a person last
    /// saw it since ([`super::SessionSeen`]), across its restarts: it serves
    /// [`super::SESSION_SEEN`] and reports them with each session job
    /// ([`super::JobSummary::seen`]) and listed session
    /// ([`super::DetailedSessionSummary::seen`]). An earlier daemon reports
    /// neither and answers [`super::SESSION_SEEN`] with
    /// [`crate::ErrorCode::MethodNotFound`], so a client keeps Done itself.
    SessionSeen,
    /// It links machines: it serves the `rho/mesh/*` methods, which link it
    /// to the other rho daemons of the same person, let their sessions
    /// drive its own, and tell the sessions that started or prompted each
    /// of its sessions' turns how the turn ended ([`super::MESH_NOTICES`]).
    /// It links only with a machine that names it too, refusing any other
    /// with [`crate::ErrorCode::MachineNeedsUpdate`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the Mesh feature gate; every daemon is a mesh node.
    ///
    /// A daemon of an earlier minor cannot be linked, so a client tells one
    /// that can by this name until then.
    Mesh,
    /// It serves [`super::MESH_GRANT_UPDATE`], which changes only the parts
    /// of a linked machine's grant it names. A daemon that names
    /// [`Self::Mesh`] but not this answers it with
    /// [`crate::ErrorCode::MethodNotFound`], so a client changes a grant
    /// there with [`super::MESH_GRANT_SET`], or shows it read-only where
    /// it holds a part or a mode the client does not know.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the GrantUpdates feature gate with the Mesh one; every daemon serves rho/mesh/grant/update.
    ///
    /// A daemon of an earlier minor does not serve the method, so a client
    /// tells one that does by this name until then.
    GrantUpdates,
    /// It takes [`super::SessionNewQuery::started_by_machine`] from a
    /// linked machine that starts a session with no session of its own, as
    /// an outside agent's call there does, and reports it as
    /// [`super::JobSummary::started_by_machine`] and
    /// [`super::DetailedSessionSummary::started_by_machine`]; it lists the
    /// sessions its own outside agents started on linked machines in
    /// [`super::SessionListDetailedResponse::remote_by_holder`]. An earlier
    /// daemon ignores the field, so a machine sends it only to a daemon
    /// that names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the MachineStarter feature gate with the Mesh one; every daemon takes a machine as a session's starter.
    ///
    /// A daemon of an earlier minor ignores the field, so a machine tells
    /// one that takes it by this name until then.
    MachineStarter,
    /// It serves [`super::SESSION_CONTROL_ACT`] on its own socket: it runs
    /// a session-control call for a front end outside any session, as
    /// `rho mcp serve`, which sends it every call. An earlier daemon
    /// answers the method with [`crate::ErrorCode::MethodNotFound`], so a
    /// front end that needs it asks for the daemon to be restarted.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the ControlAct feature gate; every daemon serves rho/session_control/act.
    ///
    /// A daemon of an earlier minor does not serve the method, so a front
    /// end tells one that does by this name until then.
    ControlAct,
    /// It serves [`super::MCP_GET`]: what it knows about this machine's
    /// `rho mcp serve`, read-only. An earlier daemon answers the method
    /// with [`crate::ErrorCode::MethodNotFound`], so a client shows no MCP
    /// server for it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the McpStatus feature gate; every daemon serves rho/mcp/get.
    ///
    /// A daemon of an earlier minor does not serve the method, so a client
    /// tells one that does by this name until then.
    McpStatus,
    /// It opens a session of another runtime than rho's with the options
    /// [`super::SessionNewQuery::runtime_options`] names, takes
    /// [`super::SessionChange::RuntimeOptions`], sends
    /// [`super::SessionEvent::RuntimeOptions`], and lists each runtime's
    /// options in [`super::RuntimeInfo::options`]. An earlier daemon
    /// ignores the field, opening the session on the agent's defaults, so a
    /// client sends it only to a daemon that names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the RuntimeOptions feature gate; every daemon takes a session's runtime options.
    ///
    /// A daemon of an earlier minor ignores the field, so a client tells
    /// one that takes it by this name until then.
    RuntimeOptions,
    /// It takes [`super::SessionChange::StartedSessionReasoning`] and
    /// reports [`super::StartedSessionDefaults::reasoning`]. An earlier
    /// daemon refuses the change, so a client offers the choice only to a
    /// daemon that names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the StartedSessionReasoning feature gate; every daemon takes a reasoning level for the sessions a session starts.
    ///
    /// A daemon of an earlier minor refuses the change, so a front end
    /// tells one that takes it by this name until then.
    StartedSessionReasoning,
    /// Child sessions follow their starter's choice live. Changes apply
    /// immediately, including [`super::SESSION_STARTED_INHERIT`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the StartedSessionsInherit feature gate.
    ///
    /// Earlier daemons copy the choice and defer changes until turn end.
    StartedSessionsInherit,
    /// It vouches for a person's client to the machines linked with
    /// it, and takes such a vouch: it serves [`super::DEVICE_VOUCH`],
    /// [`super::MESH_DEVICE_MINT`] and [`super::MESH_ACCEPT_VOUCHED`],
    /// links a machine with every machine one is linked with and removes one
    /// from every machine ([`super::MESH_LINK_ALL`],
    /// [`super::MESH_VOUCH_LINK`], [`super::MESH_LINK_MINT`],
    /// [`super::MESH_REMOVE_EVERYWHERE`], [`super::MESH_UNLINK_PEER`]),
    /// keeps the client id a device sends when it redeems its code
    /// ([`crate::PairRequest::client_id`]), and reports
    /// [`super::LinkedMachine::vouch_accepted`]. It revokes a client's
    /// devices everywhere, and takes such a revoke: it serves
    /// [`super::DEVICE_REVOKE_EVERYWHERE`], [`super::DEVICE_REVOKES`],
    /// [`super::DEVICE_REVOKES_DISMISS`] and [`super::MESH_DEVICE_REVOKE`],
    /// and lists [`super::Device::also_on`]. A machine asks a linked
    /// machine to mint or revoke only once that machine's link hello names
    /// this; an earlier one would refuse the call with
    /// [`crate::ErrorCode::NotForLinkedMachines`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the JoinOnce feature gate with the Mesh one; every daemon vouches for devices.
    ///
    /// A daemon of an earlier minor does not serve the methods, so a client
    /// and a linked machine tell one that does by this name until then.
    JoinOnce,
    /// Its [`super::RuntimeInfo::options`] list only the options a person
    /// chooses, such as Devin's `platform`; a session may still name the
    /// agent's others in its runtime options. An earlier daemon lists every
    /// option the agent offers, so a client shows the options as choices
    /// only from a daemon that names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the PersonRuntimeOptions feature gate; every daemon lists only the options a person chooses.
    ///
    /// A daemon of an earlier minor lists every option, so a client tells
    /// one that lists only a person's by this name until then.
    PersonRuntimeOptions,
    /// It opens a session in the permission mode
    /// [`super::SessionNewQuery::permission_mode`] asks for.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the NewSessionPermissionMode feature gate; every daemon opens a session in the mode its new asks for.
    ///
    /// A daemon of an earlier minor ignores the field and opens the session
    /// in its config's mode, so a client tells one that takes it by this
    /// name until then.
    NewSessionPermissionMode,
    /// It checks the fingerprint an answer echoes
    /// ([`super::SessionAnswerQuery::fingerprint`]) against the open
    /// request, refusing a mismatch as
    /// [`crate::ErrorCode::FingerprintMismatch`]. An earlier daemon ignores
    /// the field and takes the answer unchecked, so a client sends an
    /// answer from a push notification only on a connection whose hello
    /// names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the AnswerFingerprints feature gate; every daemon checks an answer's fingerprint.
    ///
    /// A daemon of an earlier minor takes a fingerprinted answer unchecked,
    /// so a client tells one that checks it by this name until then.
    AnswerFingerprints,
    /// It takes [`super::SessionSteerQuery::idempotency_key`]: a steer sent
    /// again with the key of an earlier steer on the session stages
    /// nothing and answers with that steer's id. An earlier daemon ignores
    /// the key and stages the steer again, so a client sends a steer again
    /// on its own, as after a dropped connection, only to a daemon that
    /// names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the SteerRetries feature gate; every daemon takes a steer's idempotency key.
    ///
    /// A daemon of an earlier minor stages a steer sent again twice, so a
    /// client tells one that takes the key by this name until then.
    SteerRetries,
    /// It says who is behind each session's turn
    /// ([`super::JobSummary::prompted_by`]). An earlier daemon never does,
    /// so a client that alerts a person only for the turns they wait on
    /// tells one that does by this name.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the PromptedBy feature gate; every daemon says who is behind a session's turn.
    ///
    /// The field is absent from a daemon of an earlier minor, as it is for a
    /// session without a turn, so a client tells the two apart by this name
    /// until then.
    PromptedBy,
    /// It copies the secrets MCP servers read from its credential store: it
    /// takes [`super::SecretItem::McpStored`] in [`super::SYNC_EXPORT`],
    /// [`super::SYNC_COMPARE`] and the `sealed` bundle of
    /// [`super::MCP_CONFIG_SET`]. An earlier daemon refuses the item with
    /// [`crate::ErrorCode::InvalidParams`], so a client copies stored
    /// secrets only when both the source and the target name this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the StoredMcpSecrets feature gate; every daemon copies stored MCP secrets.
    ///
    /// A daemon of an earlier minor refuses the item, so a client tells one
    /// that takes it by this name until then.
    StoredMcpSecrets,
    /// It chooses the forge that serves a pull request's host: it serves
    /// [`super::FORGE_LIST`] and [`super::FORGE_ACT`], gives
    /// [`super::PullRequestDetail::actions`], and edits
    /// [`super::ConfigTable::Forges`]. An earlier daemon answers the methods
    /// with [`crate::ErrorCode::MethodNotFound`], so a client that needs
    /// them asks for rho to be updated.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the Forges and HostForge feature gates; every daemon serves rho/forge/*.
    ///
    /// A daemon of an earlier minor does not serve the methods, so a client
    /// tells one that does by this name until then.
    Forges,
    /// It runs an agent written for rho's loop, such as `lead`, on another
    /// runtime: `rho/session/new` takes `runtime` with an `agent` that is
    /// not the runtime's own, and [`super::AgentInfo::runtimes`] lists where
    /// each agent can run. An earlier daemon refuses the pair with
    /// [`crate::ErrorCode::InvalidParams`], so a client offers it only where
    /// the daemon names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the AgentRuntimes feature gate; every daemon runs an agent on each runtime it lists.
    ///
    /// A daemon of an earlier minor refuses such a session, so a client
    /// tells one that opens it by this name until then.
    AgentRuntimes,
    /// It tells whether Claude Code or Antigravity is signed in on its
    /// machine and runs their own sign-ins for a client: it serves
    /// [`super::RUNTIME_SIGN_IN_STATUS`], [`super::RUNTIME_LOGIN`] and
    /// [`super::RUNTIME_LOGIN_CODE`]. A daemon that does not name it may
    /// answer them with [`crate::ErrorCode::MethodNotFound`].
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the RuntimeSignIn feature gate; every daemon signs runtimes' agents in.
    ///
    /// A daemon of an earlier minor does not serve the methods, so a client
    /// tells one that does by this name until then.
    RuntimeSignIn,
    /// It serves [`super::WORKTREE_LIST`] and [`super::WORKTREE_DELETE`] to
    /// a connection that declared [`ClientCapability::Answer`]. An earlier
    /// daemon answers them with [`crate::ErrorCode::MethodNotFound`], so a
    /// client offers to delete a worktree only once the daemon names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the WorktreeDelete feature gate; every daemon lists and deletes worktrees.
    ///
    /// A daemon of an earlier minor does not serve the methods, so a client
    /// tells one that does by this name until then.
    WorktreeDelete,
    /// It serves [`super::FS_WRITE`], which saves a text file on its
    /// machine. A daemon that names [`Self::HostFs`] but not this answers it
    /// with [`crate::ErrorCode::MethodNotFound`], so a client opens files
    /// there read-only.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the HostFsWrite feature gate; every daemon serves rho/fs/write.
    ///
    /// A daemon of an earlier minor does not serve the method, so a client
    /// tells one that does by this name until then.
    HostFsWrite,
    /// A frontend with [`ClientCapability::Answer`] can manage shared
    /// settings with `rho/shared/*`. This feature also gates
    /// [`super::MESH_SHARED_EXCHANGE`] between linked machines.
    /// It does not mean sharing is on.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the SharedSetup gate once every daemon serves rho/shared/* and rho/mesh/shared/exchange.
    SharedSetup,
    /// It keeps triggers and serves `rho/triggers/*`.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the Triggers feature gate; every daemon keeps triggers.
    ///
    /// A daemon of an earlier minor does not serve the methods, so a client
    /// tells one that does by this name until then.
    Triggers,
    /// It keeps the machine's bot and serves `rho/bot/*`.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the Bot feature gate; every daemon keeps a bot.
    ///
    /// A daemon of an earlier minor does not serve the methods, so a client
    /// tells one that does by this name until then.
    Bot,
    /// It adds a worktree for a session whose `cwd` is in no repository but
    /// holds some: one of each repository named, on one branch, under one
    /// folder the session works in
    /// ([`super::SessionNewQuery::worktree_repos`]). An
    /// earlier daemon refuses such a `cwd` with
    /// [`crate::ErrorCode::SessionOpenFailed`] and ignores
    /// `worktree_repos`, so a client offers a worktree for a folder of
    /// repositories only once the daemon names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the RepoWorktrees feature gate; every daemon adds a worktree of each repository named in a folder of them.
    ///
    /// A daemon of an earlier minor refuses the folder, so a client tells
    /// one that takes it by this name until then.
    RepoWorktrees,
    /// It serves [`super::GUEST_INSTALL`], so a client reaching it over a
    /// bridge too can have it download the pack a guest link serves. An
    /// earlier daemon only reads a pack something else put there.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the GuestPackInstall feature gate; every daemon serves the call.
    ///
    /// A daemon of an earlier minor does not serve the method, so a client
    /// tells one that does by this name until then.
    GuestPackInstall,
    /// A feature a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// Params of [`DAEMON_STATUS`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StatusParams {}

/// Result of [`DAEMON_STATUS`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
    /// ([`super::GUEST_INSTALL`]) under way, and sessions with work of
    /// their own, such as a background process. Zero is what the daemon
    /// waits for before it upgrades in place.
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
}

/// What a [`DAEMON_STATUS`] answer carries: [`DaemonStatus`], flat, and
/// what that struct cannot take in a protocol minor. A client that reads
/// only [`DaemonStatus`] ignores the rest; one that reads this type asks
/// with [`super::StatusAnswered`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add clients, network, service and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
///
/// `DaemonStatus` has only public fields and is not `#[non_exhaustive]`, so
/// a field is a major change. Until then the schema publishes
/// [`DAEMON_STATUS`]'s result as this type.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonStatusAnswer {
    #[serde(flatten)]
    pub status: DaemonStatus,
    /// How many other connections the daemon accepted a hello from and
    /// that have not left, the asking one not counted: the clients a stop
    /// or restart would disconnect, as [`crate::RestartCost::clients`] counts
    /// them. Absent from a daemon that predates it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clients: Option<u64>,
    /// Which daemon answered, as [`HelloAnswer::identity`] says. Absent from
    /// a daemon that predates it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add clients, network, service and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
    ///
    /// [`DaemonStatus`] cannot take a field in a minor, so the identity
    /// travels here, optional, until then. [`crate::serve_connection`]
    /// fills it from [`crate::Service::identity`] when
    /// [`crate::Service::answer_status`] left it empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<super::DaemonIdentity>,
    /// Where the daemon itself listens for other machines. Absent from a
    /// daemon that was not set to, whose bridge and MCP server, if any, are
    /// processes of their own, and from one that predates it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add clients, network, service and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
    ///
    /// [`DaemonStatus`] cannot take a field in a minor, so this travels here
    /// until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<super::NetworkStatus>,
    /// Whether a service keeps rho running on the daemon's machine. Absent
    /// from a daemon that predates it.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): add clients, network, service and a required identity to DaemonStatus and remove DaemonStatusAnswer, StatusAnswered and Service::answer_status.
    ///
    /// [`DaemonStatus`] cannot take a field in a minor, so this travels here
    /// until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<super::ServiceStatus>,
}

impl DaemonStatusAnswer {
    /// `status`, with `clients` other connections when the daemon counts
    /// them.
    pub fn new(status: DaemonStatus, clients: Option<u64>) -> Self {
        Self {
            status,
            clients,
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
/// [`DaemonEnding::Stop`] ([`DAEMON_STOPPING`]), interrupts running turns,
/// and exits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StopResponse {}

/// Params of [`DAEMON_RESTART`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RestartParams {}

/// Result of [`DAEMON_RESTART`]: the daemon has begun restarting. It detaches
/// every attached client as [`crate::DetachReason::Restarting`], finishes
/// in-flight responses, closes connections, each told how it restarts
/// ([`DAEMON_STOPPING`]), records the turns it interrupts
/// as interrupted, and re-executes its executable as the same process. A
/// client that connects meanwhile waits until the restarted daemon answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RestartResponse {}

/// Params of [`DAEMON_REPLACE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ReplaceParams {}

/// Result of [`DAEMON_REPLACE`]: the daemon has begun stopping, as for
/// [`DAEMON_STOP`], telling each connection [`DaemonEnding::Replace`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct ReplaceResponse {}

/// Params of the [`DAEMON_STOPPING`] notification, the last notification on
/// a connection the daemon closes: every session's
/// [`super::SESSION_DETACHED`] comes before it, and only the answers to
/// requests the daemon already read may follow it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct DaemonStoppingParams {
    /// What the daemon does once its connections are closed.
    pub ending: DaemonEnding,
}

impl DaemonStoppingParams {
    /// The notice of a daemon that ends as `ending`.
    pub fn new(ending: DaemonEnding) -> Self {
        Self { ending }
    }
}

/// What a daemon does once it closed its connections. Protocol minors may
/// add endings, and fields to [`Self::Upgrade`], which
/// [`Self::upgrade`] builds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum DaemonEnding {
    /// It exits, as for [`DAEMON_STOP`] or a signal. No daemon answers on
    /// its endpoint until something starts one, which a client that must
    /// not start a daemon the user stopped leaves to the user.
    Stop,
    /// It re-executes its executable in place, as for [`DAEMON_RESTART`],
    /// and answers on the same endpoint again: connect again. Where the
    /// platform keeps the endpoint across a restart, as on Unix, a connect
    /// waits until the restarted daemon answers; where it does not, as on
    /// Windows, retry connecting, without starting a daemon, until one
    /// answers. It had not found that executable replaced, though one
    /// replaced since the daemon last checked may run all the same. A
    /// restart that cannot re-execute ends as a stop, so a client that
    /// connects again may find no daemon.
    Restart,
    /// It re-executes in place, as [`Self::Restart`] does, an executable
    /// that was replaced and reports `version` ([`PendingUpgrade`]): an
    /// upgrade it began once idle, or a restart while that upgrade waited.
    #[non_exhaustive]
    Upgrade {
        /// The rho version the replacement reported.
        version: String,
    },
    /// It exits for a client that has another daemon, possibly of another
    /// version, take its place ([`DAEMON_REPLACE`]): that client starts it
    /// at once, or leaves it to the next client that connects, as an update
    /// that installed the new version at another path does. Retry
    /// connecting, without starting a daemon, as after a restart where the
    /// endpoint closes, so the client that asked starts the one it means
    /// to; a client that starts daemons may start one once none answered.
    Replace,
    /// An ending a newer daemon sends that this crate does not know: treat
    /// it as [`Self::Stop`] that may be followed by a daemon something else
    /// starts.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl DaemonEnding {
    /// [`Self::Upgrade`] into the replacement that reported `version`.
    pub fn upgrade(version: impl Into<String>) -> Self {
        Self::Upgrade {
            version: version.into(),
        }
    }
}

#[cfg(test)]
#[path = "daemon_tests.rs"]
mod tests;
