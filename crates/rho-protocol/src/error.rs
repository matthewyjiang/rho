//! Stable JSON-RPC error codes.

use schemars::{Schema, SchemaGenerator};

/// Declares [`ErrorCode`], [`ALL`], and each code's name and `data` type
/// from one list, so every variant is in the table [`ErrorCode::from_code`]
/// searches and [`crate::schema`] publishes. `=> Type` names the shape of a
/// code's `data`.
macro_rules! error_codes {
    (
        $(#[$enum_meta:meta])*
        pub enum ErrorCode {
            $($(#[$meta:meta])* $variant:ident = $code:literal $(=> $data:ty)?,)+
        }
    ) => {
        $(#[$enum_meta])*
        pub enum ErrorCode {
            $($(#[$meta])* $variant = $code,)+
        }

        /// Every [`ErrorCode`], which [`ErrorCode::from_code`] searches and
        /// [`crate::schema`] publishes.
        pub(crate) const ALL: &[ErrorCode] = &[$(ErrorCode::$variant,)+];

        impl ErrorCode {
            /// The variant's name, which the schema publishes with its code.
            pub(crate) const fn name(self) -> &'static str {
                match self {
                    $(Self::$variant => stringify!($variant),)+
                }
            }

            /// The schema of the error's `data`, for the codes whose `data`
            /// has a shape.
            pub(crate) fn data_schema(self, generator: &mut SchemaGenerator) -> Option<Schema> {
                match self {
                    $(Self::$variant => data_schema!(generator $($data)?),)+
                }
            }
        }
    };
}

macro_rules! data_schema {
    ($generator:ident) => {
        None
    };
    ($generator:ident $data:ty) => {
        Some($generator.subschema_for::<$data>())
    };
}

error_codes! {
    /// Every error code the daemon sends. Codes are part of the wire contract
    /// and never change meaning; protocol minors may add codes, so the enum
    /// is non-exhaustive and [`crate::RpcError`] keeps the raw integer.
    ///
    /// Each variant's discriminant is its wire integer, so the compiler
    /// rejects two variants with one code. The first five are the JSON-RPC
    /// 2.0 reserved codes. Rho's own codes use the implementation-defined
    /// server range, -32000 to -32099, and follow in name order.
    ///
    /// A new code takes an unused integer of that range at random (`shuf -i
    /// 32000-32099 -n 1`, negated), not the next one, and goes in at its
    /// name: two pull requests that each take the next code and add it last
    /// collide on both, while random codes in name order merge cleanly, and
    /// a clash left fails to compile. A code in `RETIRED` (`error_tests.rs`)
    /// is never taken again.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    #[non_exhaustive]
    #[repr(i64)]
    pub enum ErrorCode {
        /// The line was not valid JSON. Sent with a `null` id.
        ParseError = -32700,
        /// The line was JSON but not a valid JSON-RPC 2.0 request, or the
        /// request is not allowed in the connection's current state (a
        /// second `rho/hello`, or a line over [`crate::MAX_LINE_BYTES`]).
        InvalidRequest = -32600,
        /// The daemon does not implement the method.
        MethodNotFound = -32601,
        /// The method exists but its params do not match its schema, or a
        /// param is invalid, such as a session's `cwd` that is not an
        /// existing directory.
        InvalidParams = -32602,
        /// The daemon failed while handling a valid request.
        InternalError = -32603,
        /// The agent definition a `rho/agents/file/set` sends does not
        /// parse, defines another agent than the one named, or fails the
        /// `/agents` editor's checks; the message says why. Nothing was
        /// written.
        AgentInvalid = -32086,
        /// The agent a `rho/agents/*` request names cannot be changed that
        /// way: a model override for an agent that takes none, a file write
        /// or delete for an agent that is not one of the user's own files,
        /// or a file read of an internal agent, which has none. Its
        /// `access` in `rho/agents/list` says what it allows.
        AgentNotEditable = -32056,
        /// The agent a new or reopened session would run as is defined on
        /// another runtime than rho's and is not that runtime's built-in
        /// one: only the `agent` tool runs it. Open the session with
        /// [`crate::SessionNewQuery::runtime`] and no `agent` instead. `data` is a
        /// [`crate::AgentNotForSessions`] naming the agent and its runtime.
        AgentNotForSessions = -32034 => crate::AgentNotForSessions,
        /// No agent of the id a `rho/agents/*` request names loads for the
        /// params' workspace and environment, or a file skipped for an
        /// error keeps that id unavailable (`rho/agents/list` lists it
        /// among the skipped files).
        AgentNotFound = -32060,
        /// The daemon cannot tell where a new device reaches its WebSocket
        /// bridge, so [`crate::DEVICE_PAIR`] minted no code: no bridge was
        /// set up with `rho daemon bridge setup`, or one was set up by hand
        /// or by an earlier rho. Or, from a daemon that names
        /// [`crate::DaemonFeature::DevicesInBridgeStore`], to any
        /// `rho/device/*`: no bridge has recorded which credential store it
        /// reads its tokens from, so the daemon did nothing. The message
        /// says which and what to run.
        BridgeNotSetUp = -32058,
        /// [`crate::MESH_LISTEN`] could not turn this machine's bridge on,
        /// for a reason a person on this machine resolves: the message
        /// says what to do, and `data` is a [`crate::ListenRefusal`]
        /// naming it.
        CannotListen = -32096 => crate::ListenRefusal,
        /// The method needs a [`crate::ClientCapability`] this connection's
        /// `rho/hello` did not declare, such as `rho/session/answer` from an
        /// agent's session control, whose role may not declare it. Nothing
        /// was done. A connection keeps what it declared: connect again as a
        /// client that declares the capability.
        CapabilityRequired = -32023,
        /// The settings changed since the revision a `rho/config/set` was
        /// made against, or the table since the one a `rho/config/table/set`
        /// was, or a hooks file since the one a `rho/hooks/file/set` or
        /// `rho/hooks/config/set` was, or an agent file since the one a
        /// `rho/agents/file/set` or `rho/agents/file/delete` was, or the
        /// global instructions, a global prompt template or a per-model
        /// prompt since the one a `rho/instructions/file/set`,
        /// `rho/prompt_templates/file/*` or `rho/model_prompts/file/*` was, or
        /// a skill since the one a `rho/skills/file/set` or
        /// `rho/skills/delete` was, or
        /// another writer holds the file, so the daemon wrote nothing. Read
        /// them again (`rho/config/get`, `rho/config/table/get`, or the
        /// file's get), then send the change again.
        ConfigConflict = -32021,
        /// The settings file is not valid TOML, or does not load for keys
        /// the change leaves alone, so the daemon wrote nothing. Fix the
        /// file by hand, or change the keys it fails on; `rho/config/get`
        /// lists where it fails. For `rho/hooks/config/*`, the hooks file
        /// is not UTF-8 or valid TOML, or holds no `[[hook]]` tables to edit
        /// one by one, and for `rho/hooks/file/get` it is not UTF-8; fix it
        /// by hand. For `rho/instructions/file/get`, the global instructions
        /// are not UTF-8, nor, for `rho/skills/file/set`, is the `SKILL.md`
        /// it would replace.
        ConfigInvalid = -32022,
        /// The session's conversation moved on since the `tip` a
        /// `rho/session/rewind` request ([`crate::SESSION_REWIND`]) names,
        /// which its preview reported: a turn ended, a node was selected,
        /// or a change saved a row, so the rewind would undo what the
        /// preview did not show. Nothing was changed. Preview again
        /// ([`crate::SESSION_REWIND_PREVIEW`]) and send the new `tip`. For
        /// [`crate::SESSION_HISTORY`]: the session's conversation no longer
        /// holds the entry it names, as after a rewind; attach again.
        ConversationMoved = -32031,
        /// The credential store could not be opened, read, or written, as
        /// when the OS keyring is locked or the daemon has no session D-Bus
        /// to reach it (#1662). `rho/daemon/status` says why, and
        /// `rho/auth/choose_store` chooses another store.
        CredentialStoreUnavailable = -32015,
        /// The daemon is stopping: it opens no new sessions and starts no
        /// new turns, and a prompt still waiting for its turn to start when
        /// the stop begins is answered with this.
        DaemonStopping = -32007,
        /// What runs the session cannot do what the request asks, such as a
        /// rewind of a session Claude Code runs, which keeps its own
        /// conversation. Nothing was done. `data` is a
        /// [`crate::EngineUnsupported`] naming the capability, which
        /// [`crate::SessionEvent::Engine`] lists as unavailable with the
        /// reason the message gives.
        EngineUnsupported = -32033 => crate::EngineUnsupported,
        /// A variable in the daemon's environment holds the auth profile's
        /// credential, or `RHO_CREDENTIAL_STORE` chooses the credential
        /// store, and it wins over what the request would save, so saving
        /// or deleting it would change nothing (#1662). Unset it where the
        /// daemon starts and restart the daemon. `data` is a
        /// [`crate::EnvironmentOverride`] naming the variable.
        EnvironmentOverride = -32013 => crate::EnvironmentOverride,
        /// The session's open input request with that id asks something
        /// other than the answer's fingerprint names
        /// ([`crate::SessionAnswerQuery::fingerprint`]), so the daemon took
        /// nothing and left the request open: the notification the
        /// fingerprint came from is about another request. Show the
        /// session's open requests instead.
        FingerprintMismatch = -32067,
        /// [`crate::methods::FORGE_FETCH`] will not fetch the URL, and
        /// asking again will not change that: it is not `https`, its host
        /// is not the forge's or its image hosts', it redirected more than
        /// [`crate::methods::FORGE_FETCH_MAX_REDIRECTS`] times, or the
        /// picture says it is longer than asked. `message` says which, for
        /// people.
        ForgeFetchRefused = -32043,
        /// A `model` change's [handoff](crate::ContextHandoff) did not
        /// complete: every model that could write its summary failed, or it
        /// was cancelled. The session stays on the model it was on, with its
        /// history as it was; the message says why, for people. Sending the
        /// change again retries. A summary written but not saved also gets
        /// it; the session then refuses prompts and switches to another
        /// model until it is reopened, as after any compaction it could not
        /// save.
        HandoffFailed = -32092,
        /// A request other than `rho/hello` arrived before the handshake
        /// completed. Send `rho/hello` first.
        HandshakeRequired = -32000,
        /// A host call's work on the daemon's machine failed, as making a
        /// folder the daemon may not write: `message` says why, for people.
        /// Nothing was changed beyond what the message says.
        HostCallFailed = -32077,
        /// The session has no open input request with that id: another
        /// client answered it first, or the turn withdrew it, as when the
        /// turn was cancelled (#1660).
        InputNotOpen = -32011,
        /// The provider refused the API key, so the daemon saved nothing
        /// (#1662).
        KeyRefused = -32014,
        /// [`crate::MESH_LINK`] could not link the machine its pairing
        /// string names: its bridge could not be reached, refused the code
        /// (expired, used, or minted for a device), or answered as another
        /// daemon than the string names. The message says which. This
        /// machine kept nothing; link again with a new string.
        LinkFailed = -32046,
        /// The method is served on the daemon's own socket only, as
        /// [`crate::SESSION_CONTROL_ACT`] is, and a connection the bridge
        /// opened for a device asked for it. A linked machine's connection
        /// gets [`ErrorCode::NotForLinkedMachines`] instead. Nothing was
        /// done.
        LocalOnly = -32098,
        /// The daemon is already signing in to that auth profile, for this
        /// client or another (#1662). Wait for that login to finish, then
        /// start again.
        LoginBusy = -32017,
        /// No login under way has that id: it already ended, or never
        /// existed (#1662).
        LoginNotFound = -32018,
        /// [`crate::MESH_LINK`] did not link the machine its pairing string
        /// names, as that machine's rho, or this one's, is from before
        /// machines could tell each other how their sessions' turns ended
        /// ([`crate::DaemonFeature::Mesh`]): the message names the machine
        /// to update. Nothing was linked on this machine; update rho there,
        /// then link again with a new string.
        MachineNeedsUpdate = -32047,
        /// No machine linked with this one has the name or daemon id a
        /// `rho/mesh/*` request names ([`crate::MESH_LIST`] lists them).
        MachineNotLinked = -32048,
        /// The daemon could not open the session, new or saved, because it
        /// would run on the conversation model and none is chosen: the agent
        /// [`crate::methods::CONVERSATION_MODEL`] setting is unset. A session
        /// on another model, such as one its agent names, still opens. Set
        /// the setting (`rho/config/set`), signing in first if needed, then
        /// try again.
        ModelRequired = -32053,
        /// The method acts for the caller's own bridge device, such as
        /// [`crate::DEVICE_PUSH_REGISTER`], and the connection did not come
        /// through the bridge, so it has none
        /// ([`crate::Caller::bridge_device`]), or its device is no longer
        /// paired. Nothing was done. Connect through the bridge with a
        /// paired device's own token.
        NotABridgeDevice = -32039,
        /// The agent drives the session's browser, so a person's input
        /// (`rho/browser/input`, `navigate`, `tab` or `viewport`) was
        /// refused. Take the browser over first with `rho/browser/control`.
        NotDriver = -32032,
        /// A connection a linked machine opened
        /// ([`crate::Caller::bridge_peer`]) asked for what this machine does
        /// not let it do: a method other than session control, or a session
        /// call its grant here does not allow, such as starting a session
        /// when it may only read them, working outside its folders, or
        /// prompting a session that runs in a more permissive mode than its
        /// grant ([`crate::MESH_GRANT_GET`]). The message names what was
        /// refused. Nothing was done.
        NotForLinkedMachines = -32049,
        /// No model request is taking input.
        NotSteerable = -32005,
        /// The prompt or steer would take a peer conversation past its
        /// budget, so the daemon took nothing of it: the sending session and
        /// the one it goes to, neither of which started the other, have
        /// replied to each other as often as the sending session's
        /// `behavior.max_peer_conversation_hops` allows. The message names
        /// the sessions, the limit, the hops asked and what starts the count
        /// over: a message from a person to either session, or from the
        /// session that started one of them to that one.
        PeerConversationLimit = -32070,
        /// The session's runtime does not take its permission mode, so the
        /// daemon changed nothing. Either a `model` change
        /// ([`crate::SessionChange::Model`]) would hand the session off to
        /// a runtime that takes no mode at least as strict as the
        /// session's, or a new session ([`crate::SessionNewQuery`]) asked
        /// to open in a mode its runtime does not take, or its config's
        /// mode when it asked for none, and opened nothing. A handoff to a
        /// runtime that takes a stricter mode gets the closest one instead,
        /// which it reports as its
        /// [`crate::ContextHandoff::permission_mode_change`]; the daemon never loosens
        /// the mode on its own. `data` is a
        /// [`crate::PermissionModeUnsupported`] naming the runtime, the
        /// mode, and the modes the runtime takes. A person who accepts one
        /// of those sets it first, then switches, or opens the session in
        /// it. A daemon of an earlier minor refuses such a new session with
        /// [`crate::ErrorCode::SessionOpenFailed`].
        PermissionModeUnsupported = -32085 => crate::PermissionModeUnsupported,
        /// A plugin of the same name is already where an install would put
        /// it, so the daemon installed nothing. Send the install again with
        /// `force` to replace it. `data` is a [`crate::PluginConflict`]
        /// naming it.
        PluginExists = -32025 => crate::PluginConflict,
        /// `git` is not installed on the daemon's machine, or could not
        /// fetch or check out the plugin's repository; the message carries
        /// what `git` said. Nothing was changed.
        PluginFetchFailed = -32028,
        /// What an install or update fetched or names is not a plugin
        /// package: the path is missing or has no `plugin.json`, the
        /// manifest is invalid, the repository has no package where the
        /// source says, or an update would bring a package of another name.
        /// Nothing was changed.
        PluginInvalid = -32027,
        /// No plugin of that name is in the plugins roots of the scope the
        /// request names (`rho/plugins/*`), or a git-installed plugin's
        /// package is gone from its root.
        PluginNotFound = -32024,
        /// The request names a project plugin to update, and the client's
        /// environment does not trust the project
        /// (`RHO_TRUST_PROJECT_PLUGINS`), so the daemon fetched nothing.
        PluginUntrusted = -32026,
        /// The prompting client's project trust (the `RHO_TRUST_PROJECT_*`
        /// variables in its [`crate::ClientEnvironment`]) is not the trust
        /// the session opened with, so the daemon started no turn (#1779):
        /// the session would run the prompt with trust this client did not
        /// grant, or without trust it did. The session, its turns, and its
        /// attached clients are left as they were. Open a session of the
        /// client's own, or prompt with the session's trust. `data` is a
        /// [`crate::ProjectTrustMismatch`] naming the variables that
        /// differ.
        ProjectTrustMismatch = -32020 => crate::ProjectTrustMismatch,
        /// The daemon holds no private key for the sealed bundle's
        /// recipient (`rho/sync/*`): it expired, a request already opened a
        /// bundle sealed to it, or the daemon restarted. Nothing was opened.
        /// Ask this daemon for a new recipient and export again.
        SealRecipientGone = -32029,
        /// The session already has a turn running or waiting for input, or
        /// a delete under way, or another job of the daemon's writes it, so
        /// it cannot be reopened (#1661); a delete also refuses while a
        /// settings change waits or applies, or background work or a run the
        /// session started is still going. Try again once that ends.
        SessionBusy = -32004,
        /// [`crate::SESSION_CONTROL_ACT`]'s action failed or was refused.
        /// The message is what the caller sees, naming any budget with its
        /// limit and the value asked for; `data` is a
        /// [`crate::SessionControlFailure`] saying which kind of failure it
        /// is, as whether it lasts.
        SessionControlFailed = -32097 => crate::SessionControlFailure,
        /// A transcript download failed. Discard any bytes already received.
        SessionExportFailed = -32090 => crate::TranscriptFailure,
        /// Another rho process, such as the TUI, has the session open, or,
        /// for a delete, a session it started, so the daemon cannot reopen
        /// or delete it (#1661). Close it there first. Also a subagent's
        /// session while a run of the subagent in the daemon writes it.
        SessionInUse = -32012,
        /// No saved session has that id, in any workspace.
        SessionNotFound = -32003,
        /// The daemon has not loaded the session, which a request that only
        /// changes a loaded session, such as a settings change, needs.
        /// Attach to the session first, which loads it.
        SessionNotLoaded = -32016,
        /// The daemon could not open the session, for example because the
        /// config is invalid, the agent a saved session was saved as changed
        /// or is gone, the session is a workflow node's, which only its
        /// workflow continues (#1661), or, for a new session on another
        /// runtime than rho's, the client's machine does not have that
        /// runtime's program, as [`crate::RuntimeInfo::unavailable`] says.
        SessionOpenFailed = -32008,
        /// [`crate::HOST_SHELL_INPUT`] would hold more of a shell's input
        /// than the daemon keeps for it unread, so it took none of it. `data`
        /// is a [`crate::ShellInputLimit`] naming the limit and the bytes
        /// asked; the shell is not reading what is typed. Send it again
        /// once the shell reads, or in smaller pieces.
        ShellInputFull = -32065 => crate::ShellInputLimit,
        /// The daemon could not open the session because its model's auth
        /// profile has no usable credentials: none are saved or set, the
        /// store could not read them, or the provider refused them. Sign in
        /// (`rho/auth/login` or `rho/auth/key`), then try again.
        SignInRequired = -32019,
        /// The running turn refused the steering input, or a request to
        /// withdraw a steer, as when its command queue is full.
        SteerRefused = -32006,
        /// The daemon keeps no journal for the `sync` the request names
        /// (`rho/sync/status`, `revert`, `discard`): a later sync replaced
        /// it, it expired, or it was fully reverted or discarded. Nothing
        /// was changed.
        SyncNotFound = -32030,
        /// A host call would open a stream past the connection's limit on
        /// open streams, so it did nothing. `data` is a [`crate::HostStreamLimit`]
        /// naming the limit. Read or close the connection's other streams
        /// ([`crate::HOST_STREAM_CLOSE`]) first.
        TooManyHostStreams = -32064 => crate::HostStreamLimit,
        /// [`crate::SESSION_TOOL_OUTPUT`] asked for items the daemon no
        /// longer holds or does not know: their call left the conversation,
        /// as after a rewind, or the item was one only live events show,
        /// such as a `diff`'s whole files, and the session's stream no
        /// longer buffers the event that carried it. `data` is a
        /// [`crate::ToolOutputGone`] naming each; the call sent none of its
        /// items. Ask again for the others, and show the gone ones' calls as
        /// their `display` draws them.
        ToolOutputGone = -32035 => crate::ToolOutputGone,
        /// The turn ended before its prompt was saved, as when a cancel
        /// arrives before the turn begins, its time limit passes, or it
        /// fails first, for example because the provider's credentials
        /// could not be read. `data` is how it ended.
        TurnEnded = -32009 => crate::TurnOutcome,
        /// `rho/hello` named an incompatible protocol version. `data` is a
        /// [`crate::VersionRefusal`] saying which side must change and, for
        /// a client newer than the daemon, what restarting the daemon would
        /// cost and what the connection still serves.
        VersionMismatch = -32001 => crate::VersionRefusal,
        /// A vouch for a device ([`crate::DEVICE_VOUCH`], or
        /// [`crate::MESH_DEVICE_MINT`] on the machine vouched to) made no
        /// pairing. `data` is a [`crate::VouchRefusal`] saying why, and so
        /// what a person does: pair directly on that machine, update rho
        /// there, or wait until it is online. No pairing was handed out.
        VouchRefused = -32074 => crate::VouchRefusal,
    }
}

impl ErrorCode {
    /// The integer sent on the wire.
    pub const fn code(self) -> i64 {
        self as i64
    }

    /// The known code for `code`, or `None` for a code this crate does not
    /// define (for example one added by a newer protocol minor).
    pub const fn from_code(code: i64) -> Option<Self> {
        let mut index = 0;
        while index < ALL.len() {
            if ALL[index].code() == code {
                return Some(ALL[index]);
            }
            index += 1;
        }
        None
    }
}

#[cfg(test)]
#[path = "error_tests.rs"]
mod tests;
