//! What a daemon says it can do.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Something a daemon does that one of an earlier release may not, which it
/// names in [`super::HelloAnswer::features`]. Later releases may add features.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DaemonFeature {
    /// A paired frontend may opt into direct providers on [`super::LIMITS_READ`].
    DeviceLimits,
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
    /// It sends [`super::DAEMON_STOPPING`] on every connection whose hello it
    /// accepted before it closes them for a stop, a restart, or an upgrade,
    /// so a connection it closes while its client still sends and reads,
    /// without one, ended some other way, as by a crash. It also serves
    /// [`super::DAEMON_REPLACE`]. An earlier daemon closes connections without
    /// saying why, and answers [`super::DAEMON_REPLACE`] with
    /// [`crate::ErrorCode::MethodNotFound`].
    StoppingNotice,
    /// It reads [`super::JobListQuery`] for [`super::JOB_LIST`]: it follows
    /// the list with [`super::JOB_CHANGED`] and leaves finished jobs out as
    /// asked. An earlier daemon ignores every field and answers every job
    /// once, so a client polls it instead.
    JobChanges,
    /// A linked machine may follow the jobs of sessions it started. Local
    /// job followers hear [`super::REMOTE_SESSIONS_CHANGED`].
    LinkedJobChanges,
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
    /// that declared [`super::ClientCapability::Answer`]. A daemon that does not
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
    /// [`super::ClientCapability::Answer`], also one whose hello it refused for its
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
    /// declared [`super::ClientCapability::Answer`], also one whose hello it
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
    /// It accepts a suggested basename per uploaded file.
    /// NEXT_MAJOR(rho-protocol): drop the UploadNames gate once every upload receiver accepts names.
    UploadNames,
    /// Direct frontends can download saved transcripts via [`super::SESSION_EXPORT_BEGIN`].
    SessionExport,
    /// It serves [`super::HOST_SHELL_FOREGROUND`]. A daemon that does not
    /// name it answers it with [`crate::ErrorCode::MethodNotFound`].
    HostShellForeground,
    /// A paired frontend can keep a shell across connections.
    HostKeptShells,
    /// It serves the `rho/device/*` methods, such as [`super::DEVICE_PAIR`],
    /// to a connection that declared [`super::ClientCapability::Answer`]. A daemon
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
    /// It links only with a machine that speaks its protocol, refusing any
    /// other with [`crate::ErrorCode::MachineNeedsUpdate`].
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
    /// It takes [`super::SessionChange::RemoveDirectory`]. An earlier
    /// daemon refuses the change, so a client offers it only to a daemon
    /// that names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the RemoveDirectory feature gate; every daemon takes an added directory out of a session.
    ///
    /// A daemon of an earlier minor refuses the change, so a front end
    /// tells one that takes it by this name until then.
    RemoveDirectory,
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
    /// New external sessions inherit [`super::ConfigTable::RuntimeDefaults`].
    ///
    /// NEXT_MAJOR(rho-protocol): drop the RuntimeDefaults gate once every daemon supports the table.
    RuntimeDefaults,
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
    /// a connection that declared [`super::ClientCapability::Answer`]. An earlier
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
    /// A frontend with [`super::ClientCapability::Answer`] can manage shared
    /// settings with `rho/shared/*`. This feature also gates
    /// [`super::MESH_SHARED_EXCHANGE`] between linked machines.
    /// It does not mean sharing is on.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the SharedSetup gate once every daemon serves rho/shared/* and rho/mesh/shared/exchange.
    SharedSetup,
    /// It says what a restore would allow ([`super::SharedSetup::restore`])
    /// and which machines still have to stop
    /// ([`super::SharedSetup::stopping`]), and checks what the person saw
    /// ([`super::SharedStopParams::allows`],
    /// [`super::SharedSetQuery::replaces`]). An earlier daemon leaves the
    /// first two out and ignores the others.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the SharedChecks gate once every daemon that names SharedSetup does this.
    SharedChecks,
    /// It serves [`super::FORGE_DIFF`], which reads what a pull request
    /// changes. A daemon that names [`Self::Forges`] but not this answers it
    /// with [`crate::ErrorCode::MethodNotFound`], so a client opens the
    /// changes in a browser.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the ForgeDiff feature gate; every daemon serves rho/forge/diff.
    ///
    /// A daemon of an earlier minor does not serve the method, so a client
    /// tells one that does by this name until then.
    ForgeDiff,
    /// It serves [`super::FORGE_SHOW`], which reads a pull request that no
    /// session has linked. A client opens such a one itself only once the
    /// daemon names this, and else in a browser.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the ForgeShow feature gate; every daemon serves rho/forge/show.
    ///
    /// A daemon of an earlier minor does not serve the method, so a client
    /// tells one that does by this name until then.
    ForgeShow,
    /// It keeps triggers and serves `rho/triggers/*`.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the Triggers feature gate; every daemon keeps triggers.
    ///
    /// A daemon of an earlier minor does not serve the methods, so a client
    /// tells one that does by this name until then.
    Triggers,
    /// It keeps a session's queue: it takes [`super::SessionPromptQuery::queue`],
    /// serves `rho/session/queue/*` and reports the queue
    /// ([`super::SessionEvent::Queue`]). An earlier daemon answers a prompt
    /// sent during a turn with [`crate::ErrorCode::SessionBusy`], whatever
    /// it carries.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the PromptQueue feature gate; every daemon keeps sessions' queues.
    ///
    /// A daemon of an earlier minor keeps no queue, so a client tells one
    /// that does by this name until then.
    PromptQueue,
    /// Serves [`super::SESSION_QUEUE_SEND_NOW`] for staged steers.
    ///
    /// NEXT_MAJOR(rho-protocol): drop the SendNow gate once all daemons support manual hand-over.
    SendNow,
    /// It keeps the machine's bot and serves `rho/bot/*`.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the Bot feature gate; every daemon keeps a bot.
    ///
    /// A daemon of an earlier minor does not serve the methods, so a client
    /// tells one that does by this name until then.
    Bot,
    /// Bot snapshots carry stable machine-local IDs. Send those IDs on
    /// management requests; older daemons would ignore them.
    ///
    /// NEXT_MAJOR(rho-protocol): require bot IDs without a capability check.
    MultipleBots,
    /// Accepts a custom look in `rho/bot/add` and `rho/bot/set`. Earlier
    /// daemons silently ignore it, so offer only faces without this feature.
    BotLook,
    /// Accepts a PNG with a bot look and can update its Discord picture.
    BotDiscordPicture,
    /// It serves `rho/bot/linked/*`, so the bot of a machine it is linked
    /// with can use folders here.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the LinkedBot feature gate; every daemon serves rho/bot/linked/*.
    LinkedBot,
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
    /// It takes a trigger's own daily limit ([`super::Trigger::daily_limit`]).
    /// An earlier daemon ignores it and keeps the normal one, so a client
    /// sends it only once the daemon names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the TriggerDailyLimit feature gate; every daemon takes a trigger's daily limit.
    ///
    /// A daemon of an earlier minor ignores the field, so a client tells one
    /// that takes it by this name until then.
    TriggerDailyLimit,
    /// It accepts [`super::TriggerTime::Once`]. Earlier daemons do not.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the TriggerOnce gate when all daemons accept one-time schedules.
    TriggerOnce,
    /// It holds a steer to [`super::SessionSteerQuery::max_permission_mode`].
    /// An earlier daemon ignores the field and takes the steer whatever the
    /// session's mode, so a client that must hold a steer to a mode sends it
    /// only to a daemon that names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the SteerModeCaps feature gate; every daemon holds a steer to its mode cap.
    ///
    /// A daemon of an earlier minor takes the steer unchecked, so a client
    /// tells one that checks it by this name until then.
    SteerModeCaps,
    /// It takes the agent and the permission mode of a trigger's new sessions
    /// ([`super::Trigger::agent`], [`super::Trigger::permission_mode`]). An
    /// earlier daemon ignores both, so a client sends either only once the
    /// daemon names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the TriggerAgentAndMode feature gate; every daemon takes a trigger's agent and permission mode.
    ///
    /// A daemon of an earlier minor ignores the fields, so a client tells one
    /// that takes them by this name until then.
    TriggerAgentAndMode,
    /// It keeps where the person put a pinned session among the pinned ones
    /// ([`super::SessionMarkParams::place`]) and a bot among the bots
    /// ([`super::BotSetParams::place`]). An earlier daemon ignores both, so a
    /// client sends either only once the daemon names this.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the CustomOrder feature gate; every daemon keeps the person's order.
    CustomOrder,
    /// A prompt it keeps can be one for the turn under way to read
    /// ([`super::SessionPromptQuery::steer`]). An earlier daemon runs such a
    /// prompt as a turn of its own, so a client that wants it read sooner
    /// sends [`super::SESSION_STEER`] there, which nothing keeps.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the PromptSteers feature gate; every daemon keeps a prompt the turn under way reads.
    PromptSteers,
    /// Accepts a session's prompt with both [`super::SessionPromptQuery::queue`]
    /// and [`super::SessionPromptQuery::steer`] on the local connection.
    /// An earlier daemon supports this combination only for a person's prompt.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the AgentPromptSteers gate and the fallback to a separate steer on busy.
    AgentPromptSteers,
    /// Accepts [`super::SessionPromptQuery::about`] in a bot's private chat.
    /// Earlier daemons ignore it, losing the quote or the reaction.
    ///
    /// NEXT_MAJOR(rho-protocol): drop the PromptAbout gate and move about onto SessionPromptParams and SessionEvent::UserMessage.
    PromptAbout,
    /// A `model` change that moves a session of Rho's loop to Claude Code
    /// ([`super::SessionChange::Model`]) keeps the session's agent, such as a
    /// `lead`, and applies while the sessions it started still work. An
    /// earlier daemon runs Claude Code's own agent from then on, or refuses
    /// the change while they work.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the SwitchKeepsAgent feature gate.
    SwitchKeepsAgent,
    /// Accepts [`super::NewSessionMark::DoneBy`] locally and over a link.
    ///
    /// NEXT_MAJOR(rho-protocol): drop the AgentDone gate when all daemons check the starter.
    AgentDone,
    /// It keeps where the person put any session ([`super::SESSION_PLACE`]),
    /// whatever mark it has or gets, and lists when each was created
    /// ([`super::DetailedSessionSummary::created_at`]). An earlier daemon
    /// keeps the place of a pinned session alone, until its next mark.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the SessionPlace feature gate; every daemon keeps every session's place.
    SessionPlace,
    /// [`super::DAEMON_UPDATE`] and [`super::DAEMON_UPDATE_CHECK`] take a
    /// [`super::ReleaseChannel`], which switches the machine between Stable
    /// and the beta. An earlier daemon ignores it and updates as usual.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-protocol): drop the ReleaseChannels feature gate and RefusedConnection::release_channels; every daemon takes a channel.
    ReleaseChannels,
    /// A feature a newer daemon names that this crate does not know.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}
