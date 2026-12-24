//! Optional host features the host opted into at `initialize`.
//!
//! ACP lets an agent send `compaction_update` and `notice` only to clients
//! that advertise `clientCapabilities.session.compaction` and `.notices`,
//! `type: "boolean"` config options only to clients that advertise
//! `clientCapabilities.session.configOptions.boolean`, and
//! `elicitation/create` in form mode only to clients that advertise
//! `clientCapabilities.elicitation.form`, and in URL mode only to clients that
//! advertise `.url`. Other hosts keep the baseline: `/compact` replies with an
//! agent message, automatic compaction shows only in `usage_update`, notices
//! are agent messages, on/off options are two-value selects, the sessions
//! they open offer no questionnaire tool and decline MCP elicitation (a
//! question in a session another client opened is left to that client),
//! and sign-in runs in a terminal. Rho asks no host for `fs/*` or `terminal/*`: the daemon runs
//! the session's tools on its own disk and processes.

use std::sync::{Arc, PoisonError, RwLock};

use agent_client_protocol::v1::schema::InitializeRequest;

use super::AcpClientPort;

/// Features beyond the ACP baseline that the connected host accepts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct HostFeatures {
    /// Compaction lifecycle cards (`compaction_update`).
    pub(super) compaction: bool,
    /// Live, dismissible user notices (`notice`).
    pub(super) notices: bool,
    /// How on/off session config options are drawn.
    pub(super) toggles: Toggles,
    /// Form-mode `elicitation/create`: questions put to the user.
    pub(super) forms: Forms,
    /// URL-mode `elicitation/create`: links the user opens, such as a
    /// provider's sign-in page.
    pub(super) urls: bool,
    /// Terminal auth methods (`clientCapabilities.auth.terminal`): the host
    /// runs `rho acp --login <auth>` in a terminal.
    pub(super) terminal: bool,
    /// Which turns the host can be told of, by its protocol version.
    pub(super) turns: Turns,
}

/// Which of a session's turns a host can be told of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Turns {
    /// Only its own prompts' (ACP v1): its prompt's response is the turn.
    #[default]
    Prompted,
    /// Any, by `state_update` (ACP v2), so the daemon may start a turn of
    /// its own when background work finishes.
    Any,
}

/// The shape of an on/off session config option, such as `fast_mode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Toggles {
    /// The ACP baseline: a two-value `select`.
    #[default]
    Select,
    /// `type: "boolean"`, which the host draws as a switch.
    Boolean,
}

/// Whether, and how, the host draws form-mode elicitations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Forms {
    /// The host advertised no form support.
    #[default]
    Unavailable,
    Available(FormDialect),
}

/// How a form-capable host draws the schema, which decides how choice
/// questions are shaped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FormDialect {
    /// A host that draws the ACP form schema as specified.
    Standard,
    /// T3 Code (`clientInfo.name` "t3-code"). It turns each property into
    /// one question listing its top-level `enum` values that also accepts
    /// free text, requires every property, and answers each with one string.
    T3Code,
}

impl HostFeatures {
    /// Whether the host shows terminals the agent owns (ACP v2 `terminal`
    /// tool content and display-only terminals). An ACP v1 host's
    /// terminals are its own, created with `terminal/create`, so it is
    /// never sent one of Rho's.
    pub(super) const fn display_terminals(self) -> bool {
        match self.turns {
            Turns::Any => true,
            Turns::Prompted => false,
        }
    }

    /// Whether the host is told of a session's subagents, and the sessions
    /// it starts, as child sessions (ACP v2). An ACP v1 host hears only
    /// their results.
    pub(super) const fn child_sessions(self) -> bool {
        self.display_terminals()
    }

    pub(super) fn from_initialize(request: &InitializeRequest, turns: Turns) -> Self {
        let capabilities = &request.client_capabilities;
        let session = capabilities.session.as_ref();
        let toggles = match session
            .and_then(|session| session.config_options.as_ref())
            .and_then(|options| options.boolean.as_ref())
        {
            Some(_) => Toggles::Boolean,
            None => Toggles::Select,
        };
        let elicitation = capabilities.elicitation.as_ref();
        let advertises_forms = elicitation.is_some_and(|elicitation| elicitation.form.is_some());
        let client = request.client_info.as_ref().map(|info| info.name.as_str());
        let forms = match (advertises_forms, client) {
            (false, _) => Forms::Unavailable,
            (true, Some("t3-code")) => Forms::Available(FormDialect::T3Code),
            (true, _) => Forms::Available(FormDialect::Standard),
        };
        Self {
            compaction: session.is_some_and(|session| session.compaction.is_some()),
            notices: session.is_some_and(|session| session.notices.is_some()),
            toggles,
            forms,
            urls: elicitation.is_some_and(|elicitation| elicitation.url.is_some()),
            terminal: capabilities.auth.terminal,
            turns,
        }
    }
}

/// The host's choices and connection, recorded by `initialize` and read by
/// every session. Every connection begins with `initialize`: the
/// protocol router that picks the version rejects anything else first.
#[derive(Default)]
pub(super) struct NegotiatedFeatures(RwLock<Option<Negotiated>>);

type Negotiated = (HostFeatures, Arc<dyn AcpClientPort>);

impl NegotiatedFeatures {
    /// Keeps the first `initialize`: ACP v1 negotiates capabilities once per
    /// connection.
    pub(super) fn record(
        &self,
        request: &InitializeRequest,
        client: Arc<dyn AcpClientPort>,
        turns: Turns,
    ) {
        self.0
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(|| (HostFeatures::from_initialize(request, turns), client));
    }

    /// Replaces what an earlier `initialize` recorded. ACP v2 lets the host
    /// repeat `initialize` before its first other request, and the latest
    /// one that succeeded is authoritative, so call this only once one has.
    pub(super) fn replace(
        &self,
        request: &InitializeRequest,
        client: Arc<dyn AcpClientPort>,
        turns: Turns,
    ) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) =
            Some((HostFeatures::from_initialize(request, turns), client));
    }

    pub(super) fn get(&self) -> HostFeatures {
        self.read()
            .as_ref()
            .map(|(features, _)| *features)
            .unwrap_or_default()
    }

    pub(super) fn client(&self) -> Option<Arc<dyn AcpClientPort>> {
        self.read().as_ref().map(|(_, client)| Arc::clone(client))
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Option<Negotiated>> {
        self.0.read().unwrap_or_else(PoisonError::into_inner)
    }
}
