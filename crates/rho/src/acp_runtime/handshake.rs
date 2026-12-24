//! Bounded setup steps. Prompt turns themselves have no runtime time limit.

use super::{
    connection::classified,
    latest_options::LatestOptions,
    person::Attendance,
    policy::{AcpAgentPolicy, AcpProtocol, SessionConfigChoice},
    reopen::Reopen,
};
use crate::runtime_options::RuntimeOptions;
use agent_client_protocol::{
    schema::ProtocolVersion,
    v1::schema::{
        AuthenticateRequest, ClientCapabilities, ElicitationCapabilities,
        ElicitationFormCapabilities, Implementation, InitializeRequest, LoadSessionResponse,
        NewSessionRequest, NewSessionResponse, ResumeSessionResponse, SessionConfigId,
        SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory,
        SessionConfigSelectOptions, SessionConfigValueId, SessionModeId, SessionModeState,
        SessionUpdate, SetSessionConfigOptionRequest, SetSessionModeRequest,
    },
    v1::{ActiveSession, ConnectionTo, SessionSetup},
    Agent, Error,
};
use std::{future::Future, sync::Mutex, time::Duration};

// Receipt: a recorded ACP agent (Cursor, n=14) took 420–503 ms to
// `initialize` and 2411–3381 ms for `session/new`; ten seconds is about 3x the
// worst cold handshake. The recordings are in the history of the commit that
// removed the cursor runtime.
pub(super) const HANDSHAKE_STEP_BUDGET: Duration = Duration::from_secs(10);

pub(super) fn error(message: impl Into<String>) -> Error {
    let mut error = Error::internal_error();
    error.message = message.into();
    error
}

/// The `data` key that marks an error for people, whose message a run
/// reports as it is ([`refusal`]). Set in process; an agent's error could
/// carry it too, which only drops the `acp:` prefix from its message.
const REFUSAL: &str = "rho/refusal";

/// An error that tells people why the run can't start and what to do, in the
/// words of its policy, such as a [`super::policy::SessionDefault`]'s or
/// [`AcpAgentPolicy::opened`]'s: the run reports its
/// message without the `acp:` prefix of the driver's own errors.
pub(super) fn refusal(message: String) -> Error {
    error(message).data(serde_json::json!({ REFUSAL: true }))
}

/// Whether `source` is a [`refusal`].
pub(super) fn is_refusal(source: &Error) -> bool {
    source
        .data
        .as_ref()
        .and_then(|data| data.get(REFUSAL))
        .is_some_and(|marked| marked == true)
}

/// The most values an error lists before saying how many more. Receipt:
/// Devin's paged `repos` reached 122 values on a personal login
/// (2026-12-10), a refusal of thousands once paged; 20 keep it readable.
const NAMED_IN_ERROR: usize = 20;

pub(super) async fn bounded<T>(
    step: &str,
    future: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    within(HANDSHAKE_STEP_BUDGET, step, future)
        .await?
        .map_err(|source| refused(step, &source))
}

/// [`bounded`] by the policy's own budget ([`AcpAgentPolicy::step_budget`]),
/// for a request whose refusal the policy reads ([`classified`]).
pub(super) async fn bounded_by<P: AcpAgentPolicy, T>(
    policy: &Mutex<P>,
    step: &str,
    future: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    let budget = policy.lock().expect("ACP policy").step_budget();
    within(budget, step, future)
        .await?
        .map_err(|source| refused(step, &classified(policy, source)))
}

async fn within<T>(
    budget: Duration,
    step: &str,
    future: impl Future<Output = T>,
) -> Result<T, Error> {
    tokio::time::timeout(budget, future).await.map_err(|_| {
        error(format!(
            "acp: {step} exceeded handshake step budget {} s",
            budget.as_secs()
        ))
    })
}

/// The run's error for `step`, which the agent refused with `source`. It
/// keeps the agent's code, which says when the agent wants a sign-in.
pub(super) fn refused(step: &str, source: &Error) -> Error {
    let mut refused = error(format!("acp: {step}: {source}"));
    refused.code = source.code;
    refused
}

/// The `initialize` Rho sends as a client: it names Rho, with the version
/// `rho --version` prints, and keeps the constructor's capability defaults,
/// which advertise no filesystem, terminal, or subagent support. Do not
/// enable capabilities we cannot fulfill: only a run a person attends
/// advertises form elicitation, so an agent nobody attends never waits on
/// a question.
pub(super) fn initialize_request(attendance: Attendance) -> InitializeRequest {
    let request = InitializeRequest::new(ProtocolVersion::V1)
        .client_info(Implementation::new("rho", env!("CARGO_PKG_VERSION")).title("Rho"));
    match attendance {
        Attendance::Attended => {
            request.client_capabilities(ClientCapabilities::new().elicitation(
                ElicitationCapabilities::new().form(ElicitationFormCapabilities::new()),
            ))
        }
        Attendance::Unattended => request,
    }
}

/// What the driver uses of the agent's `initialize`: its version and optional
/// extensions.
#[derive(Clone, Debug, Default)]
pub(super) struct AgentFeatures {
    /// The version the agent named itself with.
    pub(super) version: Option<String>,
    /// How the agent takes a message mid-turn; `None` when it does not.
    pub(super) steering: Option<super::steering::Dialect>,
    /// How the agent reopens a session it set up earlier, in another
    /// process too; `None` when it cannot.
    pub(super) reopen: Option<Reopen>,
    /// The agent takes an MCP server carried over this connection
    /// (`mcpCapabilities.acp`).
    pub(super) mcp_over_acp: bool,
    /// The agent takes image content blocks in `session/prompt`
    /// (`promptCapabilities.image`).
    pub(super) image: bool,
    /// The agent takes directories beside its session's own
    /// (`sessionCapabilities.additionalDirectories`).
    pub(super) added_dirs: bool,
}

/// What a session set up with, new or reopened: the modes the policy's
/// required one must be among. Its config options are
/// [`LatestOptions`]'s, as they change while it sets up.
pub(super) struct SetUp {
    modes: Option<SessionModeState>,
}

impl From<NewSessionResponse> for SetUp {
    fn from(response: NewSessionResponse) -> Self {
        Self {
            modes: response.modes,
        }
    }
}

impl From<ResumeSessionResponse> for SetUp {
    fn from(response: ResumeSessionResponse) -> Self {
        Self {
            modes: response.modes,
        }
    }
}

impl From<LoadSessionResponse> for SetUp {
    fn from(response: LoadSessionResponse) -> Self {
        Self {
            modes: response.modes,
        }
    }
}

/// Open a new session with `request`, within the step budget, and show the
/// policy the select options it offered ([`AcpAgentPolicy::config_seen`])
/// before anything sets one, then ask it whether the session may be used
/// ([`AcpAgentPolicy::opened`]). Every `session/new` goes through here.
pub(super) async fn new_session<P: AcpAgentPolicy>(
    cx: &ConnectionTo<Agent>,
    request: NewSessionRequest,
    policy: &Mutex<P>,
    features: &AgentFeatures,
) -> Result<SessionSetup<'static, Agent, NewSessionResponse>, Error> {
    let setup = bounded_by(
        policy,
        "session/new",
        cx.build_session_from(request).block_task().start_session(),
    )
    .await?;
    let offered = setup.response.config_options.as_deref().unwrap_or_default();
    let policy = policy.lock().expect("ACP policy");
    policy.config_seen(offered);
    policy
        .opened(
            &setup.session.session_id().to_string(),
            features.version.as_deref(),
        )
        .map_err(refusal)?;
    drop(policy);
    Ok(setup)
}

/// Initializes the agent on v1 (and signs in if its policy says how),
/// telling `adapter`, when set, what it said.
pub(super) async fn initialize<P: AcpAgentPolicy>(
    cx: &ConnectionTo<Agent>,
    policy: &Mutex<P>,
    attendance: Attendance,
    adapter: Option<super::adapters::Adapter<'_>>,
) -> Result<AgentFeatures, Error> {
    let response = bounded_by(
        policy,
        "initialize",
        cx.send_request(initialize_request(attendance)).block_task(),
    )
    .await
    .and_then(|response| match response.protocol_version {
        ProtocolVersion::V1 => Ok(response),
        other => Err(error(format!(
            "acp: initialize: unsupported protocol version {other}"
        ))),
    });
    let response = match response {
        Ok(response) => response,
        Err(failed) => {
            if let Some(adapter) = adapter {
                adapter.v1_failed();
            }
            return Err(failed);
        }
    };
    let image = response.agent_capabilities.prompt_capabilities.image;
    let version = response
        .agent_info
        .as_ref()
        .map(|info| info.version.clone());
    if let Some(adapter) = adapter {
        adapter.initialized(AcpProtocol::V1, AcpProtocol::V1, version.clone(), image);
    }
    let method = {
        let policy = policy.lock().expect("ACP policy");
        policy.recognize(&response).map_err(refusal)?;
        policy.auth_method(&response.auth_methods)
    };
    if let Some(method) = method {
        bounded_by(
            policy,
            "authenticate",
            cx.send_request(AuthenticateRequest::new(method))
                .block_task(),
        )
        .await?;
    }
    let dialect = policy.lock().expect("ACP policy").steering();
    let steers = dialect.supported(response.meta.as_ref());
    Ok(AgentFeatures {
        version,
        steering: steers.then_some(dialect),
        reopen: Reopen::offered(&response.agent_capabilities),
        mcp_over_acp: response.agent_capabilities.mcp_capabilities.acp,
        image,
        added_dirs: response
            .agent_capabilities
            .session_capabilities
            .additional_directories
            .is_some(),
    })
}

/// A policy may rely on its required mode as part of its fence: an agent that
/// leaves it fails the run instead of continuing unfenced.
pub(super) fn check_mode_update(
    update: &SessionUpdate,
    required: Option<&SessionModeId>,
) -> Result<(), Error> {
    if let (SessionUpdate::CurrentModeUpdate(mode), Some(required)) = (update, required) {
        if mode.current_mode_id != *required {
            return Err(error(format!(
                "acp: agent switched to mode `{}`, leaving required mode `{required}`",
                mode.current_mode_id
            )));
        }
    }
    Ok(())
}

pub(super) async fn require_mode<P: AcpAgentPolicy>(
    session: &ActiveSession<'_, Agent>,
    created: &SetUp,
    policy: &Mutex<P>,
) -> Result<(), Error> {
    let mode = policy.lock().expect("ACP policy").session_mode();
    if let Some(mode) = mode {
        if !created.modes.as_ref().is_some_and(|modes| {
            modes
                .available_modes
                .iter()
                .any(|available| available.id == mode)
        }) {
            return Err(error(format!(
                "acp: session/set_mode: required mode `{mode}` is not advertised"
            )));
        }
        bounded_by(
            policy,
            &format!("session/set_mode `{mode}`"),
            session
                .connection()
                .send_request(SetSessionModeRequest::new(
                    session.session_id().clone(),
                    mode,
                ))
                .block_task(),
        )
        .await?;
    }
    Ok(())
}

/// Set each policy-required select option, then each of the run's
/// `options`, after checking the agent advertised it with that value. The
/// policy's go first, as an agent can offer an option only once its model is
/// set, and are checked again after the run's, so an option that moves
/// another cannot move the model the policy chose. Already-current values
/// are not re-sent. One change can move others, so each choice is checked
/// against `latest`. Returns the options left out, as the model the run is
/// on does not take them ([`AcpAgentPolicy::offers_by_model`]).
pub(super) async fn require_config<P: AcpAgentPolicy>(
    session: &ActiveSession<'_, Agent>,
    latest: &LatestOptions,
    policy: &Mutex<P>,
    options: &RuntimeOptions,
) -> Result<Vec<SessionConfigId>, Error> {
    let (mut own, if_offered, late) = {
        let policy = policy.lock().expect("ACP policy");
        let own = policy.session_config();
        let late = own.iter().map(|choice| choice.id.clone());
        let late: Vec<_> = late
            .filter(|id| policy.offers_late(&id.to_string()))
            .collect();
        (own, policy.config_if_offered(), late)
    };
    for id in late {
        let step = format!("waiting for the agent to offer `{id}`");
        bounded_by(policy, &step, latest.offered(&id)).await?;
    }
    let offered = latest.current();
    own.extend(
        if_offered
            .into_iter()
            .filter(|choice| offered.iter().any(|option| option.id == choice.id)),
    );
    let chosen = runtime_choices(&own, &offered, options)?;
    let again = if chosen.is_empty() {
        Vec::new()
    } else {
        own.clone()
    };
    let mut left_out = Vec::new();
    for choice in own.into_iter().chain(chosen).chain(again) {
        let offered = latest.current();
        let by_model = || {
            let policy = policy.lock().expect("ACP policy");
            policy.offers_by_model(&choice.id.to_string())
        };
        if !offered.iter().any(|option| option.id == choice.id) && by_model() {
            left_out.push(choice.id);
            continue;
        }
        if !needs_setting(&offered, &choice)? {
            continue;
        }
        bounded_by(
            policy,
            &config_step(&choice),
            session
                .connection()
                .send_request(SetSessionConfigOptionRequest::new(
                    session.session_id().clone(),
                    choice.id,
                    choice.value,
                ))
                .block_task(),
        )
        .await?;
    }
    Ok(left_out)
}

/// The choices that set a run's runtime `options`, beside the policy's `own`,
/// among `offered`, the agent's select options; the caller orders the two.
/// One the policy sets itself, or of category `model` or `mode`, is the run's
/// model or permission mode, which fences it, and fails the run before its
/// prompt.
pub(super) fn runtime_choices(
    own: &[SessionConfigChoice],
    offered: &[SessionConfigOption],
    options: &RuntimeOptions,
) -> Result<Vec<SessionConfigChoice>, Error> {
    options
        .iter()
        .map(|(id, value)| {
            let category = offered
                .iter()
                .find(|option| option.id.to_string() == id)
                .and_then(|option| option.category.as_ref());
            let owned = own.iter().any(|choice| choice.id.to_string() == id)
                || matches!(
                    category,
                    Some(SessionConfigOptionCategory::Model | SessionConfigOptionCategory::Mode)
                );
            if owned {
                return Err(error(format!(
                    "acp: runtime option `{id}`: the run's model or permission mode sets it; choose that instead"
                )));
            }
            Ok(SessionConfigChoice {
                id: id.to_owned().into(),
                value: value.to_owned().into(),
            })
        })
        .collect()
}

/// The setup step that sets `choice`, as errors name it.
pub(super) fn config_step(choice: &SessionConfigChoice) -> String {
    format!("session/set_config_option `{}`", choice.id)
}

/// Whether `choice` must be set: `false` when it is already current, even
/// off the page of values the agent shows. Fails when `options`, the
/// agent's current select options, do not offer it.
pub(super) fn needs_setting(
    options: &[SessionConfigOption],
    choice: &SessionConfigChoice,
) -> Result<bool, Error> {
    let step = config_step(choice);
    let Some((current, values)) = options
        .iter()
        .find(|option| option.id == choice.id)
        .and_then(select_state)
    else {
        return Err(error(format!(
            "acp: {step}: the agent does not advertise select option `{}`",
            choice.id
        )));
    };
    if *current == choice.value {
        return Ok(false);
    }
    if !values.contains(&&choice.value) {
        let mut available = values
            .iter()
            .take(NAMED_IN_ERROR)
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        if values.len() > NAMED_IN_ERROR {
            available += &format!(", and {} more", values.len() - NAMED_IN_ERROR);
        }
        return Err(error(format!(
            "acp: {step}: value `{}` is not advertised (available: {available})",
            choice.value
        )));
    }
    Ok(true)
}

/// Whether `options` show `choice`'s value among its option's values, or
/// as its current value.
pub(super) fn offers(options: &[SessionConfigOption], choice: &SessionConfigChoice) -> bool {
    options
        .iter()
        .find(|option| option.id == choice.id)
        .and_then(select_state)
        .is_some_and(|(current, values)| {
            *current == choice.value || values.contains(&&choice.value)
        })
}

/// Current value and every offered value of a select option; `None` for
/// other (including future) option kinds.
pub(super) fn select_state(
    option: &SessionConfigOption,
) -> Option<(&SessionConfigValueId, Vec<&SessionConfigValueId>)> {
    let SessionConfigKind::Select(select) = &option.kind else {
        return None;
    };
    let values = match &select.options {
        SessionConfigSelectOptions::Ungrouped(options) => {
            options.iter().map(|option| &option.value).collect()
        }
        SessionConfigSelectOptions::Grouped(groups) => groups
            .iter()
            .flat_map(|group| &group.options)
            .map(|option| &option.value)
            .collect(),
        _ => return None,
    };
    Some((&select.current_value, values))
}

#[cfg(test)]
#[path = "handshake_tests.rs"]
mod tests;
