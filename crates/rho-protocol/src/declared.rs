//! What a connection declared in its `rho/hello`, and what that lets it do
//! (#1780). The one place that decides which capabilities a role may
//! declare and which methods need one. It also reads the version a hello
//! names, before the rest of it.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::Value;

use crate::methods::*;
use crate::{server_host::HostCall, ErrorCode, ProtocolVersion, RpcError};

/// The role and capabilities an accepted hello declared, and whether a
/// linked machine opened its connection, which hold until it ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Declared {
    role: ClientRole,
    capabilities: BTreeSet<ClientCapability>,
    opener: Opener,
}

/// Who opened a connection, as far as what it may call goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Opener {
    /// A client of this machine's.
    Client,
    /// A paired device, through the bridge, which may not call
    /// [`LOCAL_ONLY`].
    Device,
    /// A linked machine, through the bridge ([`crate::Caller::bridge_peer`]),
    /// which may call only [`FOR_LINKED_MACHINES`].
    LinkedMachine,
}

impl Declared {
    /// What `hello`, from a connection `opener` opened, declares, with the
    /// client it names, unless it declares a capability its role may not,
    /// or is a linked machine's and declares a role other than `agent` or
    /// any capability, which is invalid params.
    pub(crate) fn accept(
        hello: HelloParams,
        opener: Opener,
    ) -> Result<(Self, ClientInfo), RpcError> {
        let HelloParams {
            protocol: _,
            client,
            role,
            capabilities,
            build: _,
        } = hello;
        if let Some(refused) = capabilities
            .iter()
            .find(|capability| !may_declare(role, **capability))
        {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "a connection of role `{}` may not declare capability `{}`",
                    role_name(role),
                    capability_name(*refused)
                ),
            ));
        }
        match opener {
            Opener::LinkedMachine if role != ClientRole::Agent || !capabilities.is_empty() => {
                return Err(RpcError::new(
                    ErrorCode::InvalidParams,
                    "a linked machine's connection is of role `agent`, with no capability",
                ));
            }
            Opener::LinkedMachine | Opener::Device | Opener::Client => {}
        }
        Ok((
            Self {
                role,
                capabilities,
                opener,
            },
            client,
        ))
    }

    pub(crate) fn role(&self) -> ClientRole {
        self.role
    }

    /// Refuses `method` when a linked machine opened this connection and it
    /// is not session control, when the bridge opened it and the method
    /// serves this machine's own clients only, or when it needs a capability this
    /// connection did not declare. It reads no params, so the refusal comes
    /// before they are decoded.
    pub(crate) fn permit(&self, method: &str) -> Result<(), RpcError> {
        match self.opener {
            Opener::LinkedMachine if !FOR_LINKED_MACHINES.contains(&method) => {
                return Err(RpcError::new(
                    ErrorCode::NotForLinkedMachines,
                    format!(
                        "{method} is not for a linked machine: its connection may only control sessions"
                    ),
                ));
            }
            Opener::Device if LOCAL_ONLY.contains(&method) => {
                return Err(RpcError::new(
                    ErrorCode::LocalOnly,
                    format!("{method} is served on the daemon's own socket only, not through its bridge"),
                ));
            }
            Opener::LinkedMachine | Opener::Device | Opener::Client => {}
        }
        match needed_by(method).filter(|needed| !self.capabilities.contains(needed)) {
            Some(needed) => Err(RpcError::new(
                ErrorCode::CapabilityRequired,
                format!(
                    "{method} needs capability `{}`, which this connection, of role `{}`, did not declare in {HELLO}",
                    capability_name(needed),
                    role_name(self.role)
                ),
            )),
            None => Ok(()),
        }
    }
}

impl Declared {
    pub(crate) fn permit_change(&self, change: &SessionChange) -> Result<(), RpcError> {
        if change.for_started_sessions() && !self.capabilities.contains(&ClientCapability::Answer) {
            return Err(RpcError::new(
                ErrorCode::CapabilityRequired,
                format!("{SESSION_CONFIGURE} for started sessions needs capability `answer`"),
            ));
        }
        Ok(())
    }

    /// A plain runtime list only looks up programs. Running one on the
    /// client's behalf needs a person's frontend, as a host call does.
    pub(crate) fn permit_runtime_list(&self, params: &RuntimeListParams) -> Result<(), RpcError> {
        if params.refresh_path && matches!(self.opener, Opener::Device) {
            return Err(RpcError::new(ErrorCode::LocalOnly,
                format!("{RUNTIME_LIST} with `refresh_path` is served on the daemon's own socket only, not through its bridge")));
        }
        if (params.probe_sign_in || params.refresh_path)
            && !self.capabilities.contains(&ClientCapability::Answer)
        {
            let option = if params.refresh_path {
                "refresh_path"
            } else {
                "probe_sign_in"
            };
            return Err(RpcError::new(
                ErrorCode::CapabilityRequired,
                format!("{RUNTIME_LIST} with `{option}` needs capability `answer`"),
            ));
        }
        Ok(())
    }

    /// Refuses a setup that asks for surfaces from a connection that cannot
    /// act on one: `surfaces: drawn` promises the client sends what the user
    /// does with [`SESSION_SURFACE_ACTION`], which needs `answer`, so a `ui`
    /// call waiting on such a client would wait for nobody.
    pub(crate) fn permit_setup(&self, setup: &SessionSetup) -> Result<(), RpcError> {
        let answers = self.capabilities.contains(&ClientCapability::Answer);
        match setup.surfaces {
            Surfaces::Drawn if !answers => Err(RpcError::new(
                ErrorCode::CapabilityRequired,
                format!(
                    "`surfaces: drawn` needs capability `{}` to send {SESSION_SURFACE_ACTION}, which this connection, of role `{}`, did not declare in {HELLO}",
                    capability_name(ClientCapability::Answer),
                    role_name(self.role)
                ),
            )),
            Surfaces::Drawn | Surfaces::Unsupported => Ok(()),
        }
    }
}

/// The protocol a hello names, whatever else it holds.
pub(crate) fn hello_protocol(params: Option<&Value>) -> Result<ProtocolVersion, RpcError> {
    #[derive(Deserialize)]
    struct Versioned {
        protocol: ProtocolVersion,
    }
    let Some(params) = params else {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!("{HELLO} needs params"),
        ));
    };
    Versioned::deserialize(params)
        .map(|hello| hello.protocol)
        .map_err(|error| RpcError::new(ErrorCode::InvalidParams, error.to_string()))
}

/// Whether a connection of `role` may declare `capability`.
fn may_declare(role: ClientRole, capability: ClientCapability) -> bool {
    match (role, capability) {
        (ClientRole::Frontend, ClientCapability::Answer) => true,
        (ClientRole::Agent, ClientCapability::Answer) => false,
    }
}

/// The capability `method` needs, if it needs one: `answer` for each method
/// in [`NEEDS_ANSWER`]. A new method that acts for a person, as an answer
/// does, belongs there.
///
/// `rho/session/answer_question` needs none: an agent's session answers
/// through it a question asked by a session it started, never an approval,
/// and the daemon checks that against its job records. Nor does
/// `rho/session/answer_question_by_agent`, through which an agent outside
/// any session answers a question of a session its caller may drive: it
/// never reaches an approval either.
///
/// Reading what a gated method writes stays open. An agent connection may
/// still change settings (`rho/config/set` and the other settings methods)
/// and reconfigure a session (`rho/session/configure`): agents legitimately
/// tune the sessions they run. A role is declared, not authenticated, so a
/// gate keeps a client to its part; it stops no process that opens the
/// socket or reads the credential store or `config.toml` itself. Custom
/// per-method permissions may come later (#1810).
///
/// Every host call needs `answer` too ([`HostCall::handles`]): host calls
/// read and write the user's files and read their environment, which may
/// hold secrets, outside any session's approvals. The test host calls are
/// decoded by is the one gated, so a host method cannot be added ungated.
fn needed_by(method: &str) -> Option<ClientCapability> {
    (NEEDS_ANSWER.contains(&method) || HostCall::handles(method))
        .then_some(ClientCapability::Answer)
}

/// The methods [`needed_by`] gates behind `answer`, in name order, one per
/// line, so two changes that each add one do not touch the same line. Each
/// acts for a person, or could pull a secret out or send it elsewhere, which
/// a model driving session control must not do through the protocol. A
/// comment gives the reason for the entries under it, up to the next
/// comment; an entry whose reason differs from its neighbours' gets its own.
const NEEDS_ANSWER: &[&str] = &[
    // An agent definition sets the prompt and tools of every later run of
    // the agent, and an override picks the model it sends its context to,
    // so a model must not choose them for itself.
    AGENTS_FILE_DELETE,
    AGENTS_FILE_SET,
    AGENTS_MODEL_SET,
    // Preview reveals whether a destination has a key; save chooses where turns go.
    AUTH_CLIPROXYAPI_GET,
    AUTH_CLIPROXYAPI_SET,
    // The bot acts under a name of the person's, and a level lets other
    // people's text start turns and ask for work, so a model must not change
    // either. Asking Discord about its servers' channels and people is the
    // person's too; `BOT_GET` tells an agent what he chose there.
    BOT_ADD,
    BOT_CHANNEL_ADD,
    BOT_CHANNEL_CAN_READ,
    BOT_CHANNEL_DEFAULT_MODE,
    BOT_CHANNEL_LEAD,
    BOT_CHANNEL_LEVEL,
    BOT_CHANNEL_OPEN,
    BOT_CHANNEL_POST_APPROVAL,
    BOT_CHANNEL_REMOVE,
    BOT_CHANNEL_SHELL_ACCESS,
    BOT_CHANNEL_WEB_ACCESS,
    BOT_CHANNEL_WORK_APPROVAL,
    BOT_CHANNEL_WRITERS,
    BOT_CHANNELS,
    BOT_DISCORD_ADD,
    BOT_DISCORD_REMOVE,
    BOT_OPEN,
    BOT_REMOVAL,
    BOT_REMOVE,
    BOT_SET,
    // Driving a session's browser acts for the person watching it; watching
    // stays open.
    BROWSER_CLOSE,
    BROWSER_CONTROL,
    BROWSER_INPUT,
    BROWSER_NAVIGATE,
    BROWSER_TAB,
    BROWSER_VIEWPORT,
    // A put can point a provider profile's `base_url` somewhere new while
    // its saved key stays, and the next session sends the key there; a
    // forge's names a program the daemon runs.
    CONFIG_TABLE_SET,
    // Preparing a change can fetch Git sources or read arbitrary local paths.
    EXTENSIONS_APPLY,
    EXTENSIONS_PREPARE,
    // An extension may run programs as the user before command approval.
    EXTENSIONS_SET_ENABLED,
    EXTENSIONS_SET_SETTING,
    // A hook runs a command with the user's authority, outside any sandbox,
    // whenever its event fires, so a model must not add one for itself.
    HOOKS_CONFIG_SET,
    HOOKS_FILE_SET,
    // Trusting projects' hooks lets every project run such commands.
    HOOKS_TRUST_SET,
    // The global instructions join every later session's system prompt, so a
    // model must not write them for itself.
    INSTRUCTIONS_FILE_SET,
    // Only a local frontend may configure the daemon monitor.
    LIMITS_CLIPROXYAPI_ENABLE,
    LIMITS_CLIPROXYAPI_GET,
    LIMITS_CLIPROXYAPI_VALIDATE,
    // Only a frontend may refresh quota, which can run a provider CLI.
    LIMITS_READ,
    // A put may keep a server's secret while pointing the server elsewhere,
    // and the revision of a put that fills a guessed secret tells whether
    // the guess was right.
    MCP_CONFIG_SET,
    // A sign-in acts for the person whose browser approves it, and its
    // completion carries the code that signs the server in.
    MCP_LOGIN,
    MCP_LOGIN_COMPLETE,
    // A probe starts a saved server with its stored secrets.
    MCP_PROBE,
    // Accepting vouched devices lets a linked machine hand out a device's
    // full control of this one; only a person decides that.
    MESH_ACCEPT_VOUCHED,
    // A link lets another machine start sessions here, with a credential
    // of its own, and a grant says how far; only a person decides either.
    // Listening opens this machine to the network, and a new name is what
    // pairing strings and push alerts show. Linking with every machine a
    // linked machine is linked with links with each, and removing a machine
    // everywhere unlinks it on each.
    MESH_GRANT_SET,
    MESH_GRANT_UPDATE,
    MESH_LINK,
    MESH_LINK_ALL,
    MESH_LINK_CODE,
    MESH_LISTEN,
    MESH_REMOVE_EVERYWHERE,
    MESH_RENAME,
    MESH_UNLINK,
    // A per-model prompt joins the system prompt of the model's later
    // sessions, so a model must not write one for itself.
    MODEL_PROMPTS_FILE_DELETE,
    MODEL_PROMPTS_FILE_SET,
    // A plugin brings MCP servers, skills and agents to later sessions, so
    // which ones are installed and enabled is a person's choice.
    PLUGINS_INSTALL,
    PLUGINS_REMOVE,
    PLUGINS_SET_ENABLED,
    PLUGINS_UPDATE,
    // A person sends a template's text as their own prompt, so a model must
    // not choose what it says.
    PROMPT_TEMPLATES_FILE_DELETE,
    PROMPT_TEMPLATES_FILE_SET,
    // The sign-in of a runtime's agent on this machine acts for the person
    // whose browser approves it, and runs a program for them.
    RUNTIME_LOGIN,
    // An approval or a plan approval waits for a person.
    SESSION_ANSWER,
    SESSION_EXPORT_BEGIN,
    SESSION_EXPORT_CLOSE,
    SESSION_EXPORT_READ,
    SESSION_HOLD,
    // Only the person can move running tools aside for their message.
    SESSION_QUEUE_SEND_NOW,
    // Following a starter can loosen the mode of future children.
    SESSION_STARTED_INHERIT,
    SESSION_SURFACE_ACTION,
    // Only a person's client may inspect, follow or change shared settings.
    SHARED_FOLLOW,
    SHARED_GET,
    SHARED_ONLY_HERE,
    SHARED_SET,
    SHARED_START,
    SHARED_STOP,
    // A skill tells every later session what to do, so a model must not write
    // one for itself, and deleting one cannot be undone.
    SKILLS_DELETE,
    SKILLS_FILE_SET,
    // Exporting hands saved keys to whoever made the recipient key, and
    // comparing tells whether a guessed secret is right.
    SYNC_COMPARE,
    SYNC_EXPORT,
    // A trigger's check runs a command with the user's authority, and its
    // prompt starts turns, with no one there. A session's agent has the
    // `trigger` tool, which its permissions hold.
    TRIGGERS_PAUSE,
    TRIGGERS_REMOVE,
    TRIGGERS_RUN,
    TRIGGERS_SAVE,
    // Reveals activity across the entire home, not just the caller's sessions.
    USAGE_HISTORY_READ,
    // A delete takes uncommitted work with it, after a person saw what it
    // loses; the list is what they see, and hands out what a delete needs.
    WORKTREE_DELETE,
    WORKTREE_LIST,
];

/// The methods a linked machine's connection may call, in name order: session
/// control, as the `sessions` tool makes it, what it reads, what keeps
/// the link itself, vouched devices' and machines' codes, the removal of a
/// machine and a device's revoke, and the settings a person shares. No
/// terminal, file, secret, pairing of its own choosing or sync, and no
/// setting but a shared one: a link lets another machine run and talk to
/// sessions here, vouch for a device or a machine as this machine allows,
/// take a link or a device away, and pass on what a person set for all
/// their machines, nothing more. The
/// calls that start or drive a session run through
/// [`crate::LinkedService`], which holds each to the link's grant here;
/// the mints are held to this machine's vouch rules
/// ([`crate::MeshService::device_mint`], [`crate::MeshService::link_mint`]);
/// the rest read, or take access away.
const FOR_LINKED_MACHINES: &[&str] = &[
    // What the caller's bot may do in a folder here, and what it reads there:
    // no more than a session the link lets it start there could.
    BOT_LINKED_FOLDER,
    BOT_LINKED_READ,
    JOB_LIST,
    // What two linked machines say to each other over their live link,
    // each about the link to the caller alone.
    MESH_AWAY,
    // A device's code for a device the caller vouches for, which this
    // machine mints only as its own rules allow, to that caller alone.
    MESH_DEVICE_MINT,
    // A device the caller revoked everywhere, which this machine revokes
    // too: taking access away only narrows what any device may do.
    MESH_DEVICE_REVOKE,
    // The rest of what two linked machines say over their live link.
    MESH_GRANT_REPORT,
    // A link code for a machine the caller vouches for, which this machine
    // mints only as its own rules allow, to that caller alone.
    MESH_LINK_MINT,
    // The rest of what two linked machines say over their live link.
    MESH_NOTICES,
    MESH_PING,
    // The settings a person shares between machines, which this machine
    // takes only while a person has sharing on here, whom a person asked to
    // stop, both only by way of machines it lets do all a new link may, and
    // whether the caller shares, which gives it no rights.
    MESH_SHARED_EXCHANGE,
    // A machine the caller removed from every machine, which this one
    // unlinks: taking access away only narrows what any machine may do.
    MESH_UNLINK_PEER,
    // The rest of what two linked machines say over their live link.
    MESH_UNLINKED,
    // The link codes the caller asks this machine to get it from the
    // machines linked with this one, which the caller sends only as a
    // person there asked, and each of them mints only as it allows.
    MESH_VOUCH_LINK,
    // The `sessions` tool picks a new session's model from the list.
    MODEL_LIST,
    SESSION_ANSWER_QUESTION,
    SESSION_ANSWER_QUESTION_BY_AGENT,
    SESSION_CANCEL,
    SESSION_DETACH,
    SESSION_EVIDENCE,
    SESSION_HISTORY,
    SESSION_LIST,
    SESSION_MARK,
    SESSION_NEW,
    SESSION_OBSERVE,
    SESSION_PROMPT,
    SESSION_QUEUE_READ,
    SESSION_QUEUE_REMOVE,
    SESSION_STEER,
];

/// The methods only a client on the daemon's own socket may call: what
/// they may do is what the caller names, which only a process of this
/// machine may. A linked machine never reaches them either, as none is in
/// [`FOR_LINKED_MACHINES`].
const LOCAL_ONLY: &[&str] = &[
    LIMITS_CLIPROXYAPI_ENABLE,
    LIMITS_CLIPROXYAPI_GET,
    LIMITS_CLIPROXYAPI_VALIDATE,
    SESSION_CONTROL_ACT,
];

/// `role` as the wire names it.
fn role_name(role: ClientRole) -> &'static str {
    match role {
        ClientRole::Frontend => "frontend",
        ClientRole::Agent => "agent",
    }
}

/// `capability` as the wire names it.
fn capability_name(capability: ClientCapability) -> &'static str {
    match capability {
        ClientCapability::Answer => "answer",
    }
}

#[cfg(test)]
#[path = "declared_tests.rs"]
mod tests;
