//! The methods whose params or result carry more than their types could take
//! in a minor, each under a marker of its own that sends or reads them
//! whole.

use super::*;

/// [`HELLO`] as the daemon answers it, which [`crate::Client`] decodes
/// whole: [`HelloAnswer`], where [`Hello`] reads its [`HelloResponse`]
/// alone. The schema publishes the method once, under [`Hello`].
pub struct HelloAnswered;

impl Method for HelloAnswered {
    const NAME: &'static str = HELLO;
    type Params = HelloParams;
    type Result = HelloAnswer;
}

/// [`HELLO`] as the daemon reads and answers it, which a client that
/// offers compression sends and decodes whole: [`HelloQuery`] and
/// [`HelloAnswer`], where [`HelloAnswered`] sends its [`HelloParams`]
/// alone. The schema publishes the method once, under [`Hello`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add compression, host_info, hooks_setting, bridge_device and bridge_peer to HelloParams and remove HelloQuery and HelloQueried.
///
/// [`HelloAnswered`]'s params are [`HelloParams`], which cannot take a
/// field in a minor, and changing a method's params type is a major change,
/// so the offer travels on this marker until then.
pub struct HelloQueried;

impl Method for HelloQueried {
    const NAME: &'static str = HELLO;
    type Params = HelloQuery;
    type Result = HelloAnswer;
}

/// [`DAEMON_STATUS`] as the daemon answers it, which
/// [`crate::Client::request`] decodes whole: [`DaemonStatusAnswer`], where
/// [`Status`] reads its [`DaemonStatus`] alone. The schema publishes the
/// method once, under [`Status`].
pub struct StatusAnswered;

impl Method for StatusAnswered {
    const NAME: &'static str = DAEMON_STATUS;
    type Params = StatusParams;
    type Result = DaemonStatusAnswer;
}

/// [`CONFIG_SCHEMA`] as the daemon answers it, which
/// [`crate::Client::request`] decodes whole: [`ConfigSchemaAnswer`], where
/// [`ConfigSchemaMethod`] reads its [`ConfigSchema`] alone. The schema
/// publishes the method once, under [`ConfigSchemaMethod`].
pub struct ConfigSchemaAnswered;

impl Method for ConfigSchemaAnswered {
    const NAME: &'static str = CONFIG_SCHEMA;
    type Params = ConfigSchemaParams;
    type Result = ConfigSchemaAnswer;
}

/// [`SESSION_PROMPT`] as the daemon answers it, which
/// [`crate::Client::request`] decodes whole: [`SessionPromptAnswer`], where
/// [`SessionPrompt`] reads its [`SessionPromptResponse`] alone. The schema
/// publishes the method once, under [`SessionPrompt`].
pub struct SessionPromptAnswered;

impl Method for SessionPromptAnswered {
    const NAME: &'static str = SESSION_PROMPT;
    type Params = SessionPromptParams;
    type Result = SessionPromptAnswer;
}

/// [`SESSION_PROMPT`] as the daemon reads and answers it, which
/// [`crate::Client::request`] sends and decodes whole: [`SessionPromptQuery`]
/// and [`SessionPromptAnswer`], where [`SessionPromptAnswered`] sends its
/// [`SessionPromptParams`] alone. The schema publishes the method once,
/// under [`SessionPrompt`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): fold SessionPromptQuery::from into PromptAuthor as Session { id }, add unattended to SessionPromptParams and remove SessionPromptQuery, SessionPromptQueried and Service::answer_prompt_query.
///
/// [`SessionPromptParams`] cannot gain fields in a minor, so the query that
/// carries the sender travels under this marker until the major.
pub struct SessionPromptQueried;

impl Method for SessionPromptQueried {
    const NAME: &'static str = SESSION_PROMPT;
    type Params = SessionPromptQuery;
    type Result = SessionPromptAnswer;
}

/// [`SESSION_BACKGROUND_LIST`] as the daemon answers it, which
/// [`crate::Client::request`] decodes whole:
/// [`SessionBackgroundListAnswer`], where [`SessionBackgroundList`] reads
/// its [`SessionBackgroundListResponse`] alone. The schema publishes the
/// method once, under [`SessionBackgroundList`].
pub struct SessionBackgroundListAnswered;

impl Method for SessionBackgroundListAnswered {
    const NAME: &'static str = SESSION_BACKGROUND_LIST;
    type Params = SessionBackgroundListParams;
    type Result = SessionBackgroundListAnswer;
}

/// [`SESSION_MCP`] as the daemon answers it, which
/// [`crate::Client::request`] decodes whole: [`SessionMcpInventoryAnswer`],
/// where [`SessionMcp`] reads its [`SessionMcpInventory`] alone. The schema
/// publishes the method once, under [`SessionMcp`].
pub struct SessionMcpAnswered;

impl Method for SessionMcpAnswered {
    const NAME: &'static str = SESSION_MCP;
    type Params = SessionMcpParams;
    type Result = SessionMcpInventoryAnswer;
}

/// [`SESSION_MCP_RELOAD`] as the daemon answers it, which
/// [`crate::Client::request`] decodes whole: [`SessionMcpReloadAnswer`],
/// where [`SessionMcpReload`] reads its [`SessionMcpReloadResponse`] alone.
/// The schema publishes the method once, under [`SessionMcpReload`].
pub struct SessionMcpReloadAnswered;

impl Method for SessionMcpReloadAnswered {
    const NAME: &'static str = SESSION_MCP_RELOAD;
    type Params = SessionMcpReloadParams;
    type Result = SessionMcpReloadAnswer;
}

/// [`JOB_LIST`] as the daemon reads it, which [`crate::Client::request`]
/// sends whole: [`JobListQuery`], where [`JobList`] sends its
/// [`JobListParams`] alone. The schema publishes the method once, under
/// [`JobList`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add follow, finished and counts_turn_time to JobListParams and remove JobListQuery and JobListQueried.
///
/// [`JobListParams`] cannot gain fields in a minor, so the query that
/// carries them travels under this marker until the major.
pub struct JobListQueried;

impl Method for JobListQueried {
    const NAME: &'static str = JOB_LIST;
    type Params = JobListQuery;
    type Result = JobListResponse;
}

/// [`SESSION_NEW`] as the daemon reads it, which [`crate::Client::request`]
/// sends whole: [`SessionNewQuery`], where [`SessionNew`] sends its
/// [`SessionNewParams`] alone. The schema publishes the method once, under
/// [`SessionNew`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add runtime, runtime_options, permission_mode and unattended to SessionNewParams and remove SessionNewQuery, SessionNewQueried and Service::new_session_query.
///
/// [`SessionNewParams`] cannot gain fields in a minor, so the query that
/// carries the runtime travels under this marker until the major.
pub struct SessionNewQueried;

impl Method for SessionNewQueried {
    const NAME: &'static str = SESSION_NEW;
    type Params = SessionNewQuery;
    type Result = SessionNewResponse;
}

/// [`SESSION_NEW`] as the daemon reads and answers it, which
/// [`crate::Client::request`] sends and decodes whole: [`SessionNewQuery`]
/// and [`SessionNewAnswer`], where [`SessionNewQueried`] reads its
/// [`SessionNewResponse`] alone. The schema publishes the method once, under
/// [`SessionNew`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add worktrees to SessionNewResponse and remove SessionNewAnswer, SessionNewAnswered and WorktreeService::added_for.
///
/// [`SessionNewQueried`]'s result is [`SessionNewResponse`], which cannot
/// take a field in a minor, so the worktrees travel under this marker until
/// the major.
pub struct SessionNewAnswered;

impl Method for SessionNewAnswered {
    const NAME: &'static str = SESSION_NEW;
    type Params = SessionNewQuery;
    type Result = SessionNewAnswer;
}

/// [`SESSION_STEER`] as the daemon reads it, which [`crate::Client::request`]
/// sends whole: [`SessionSteerQuery`], where [`SessionSteer`] sends its
/// [`SessionSteerParams`] alone. The schema publishes the method once, under
/// [`SessionSteer`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): replace SessionSteerParams::text with content: Vec<ContentBlock>, as a prompt carries, add from, idempotency_key, expected_turn and max_permission_mode to SessionSteerParams, and remove SessionSteerQuery, SessionSteerQueried and Service::steer_session_query.
///
/// [`SessionSteerParams`] cannot gain fields in a minor, so the query that
/// carries the attachments travels under this marker until the major.
pub struct SessionSteerQueried;

impl Method for SessionSteerQueried {
    const NAME: &'static str = SESSION_STEER;
    type Params = SessionSteerQuery;
    type Result = SessionSteerResponse;
}

/// [`SESSION_ANSWER`] as the daemon reads it, which [`crate::Client::request`]
/// sends whole: [`SessionAnswerQuery`], where [`SessionAnswer`] sends its
/// [`SessionAnswerParams`] alone. The schema publishes the method once, under
/// [`SessionAnswer`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add fingerprint to SessionAnswerParams and remove SessionAnswerQuery, SessionAnswerQueried and Service::answer_session_query.
///
/// [`SessionAnswerParams`] cannot gain fields in a minor, so the query that
/// carries the fingerprint travels under this marker until the major.
pub struct SessionAnswerQueried;

impl Method for SessionAnswerQueried {
    const NAME: &'static str = SESSION_ANSWER;
    type Params = SessionAnswerQuery;
    type Result = SessionAnswerResponse;
}

/// [`SESSION_ATTACH`] as the daemon reads and answers it, which
/// [`crate::Client::request`] sends and decodes whole: [`SessionAttachQuery`]
/// and [`SessionAttachAnswer`], where [`SessionAttach`] sends its
/// [`SessionAttachParams`] and reads its [`SessionAttachResponse`] alone.
/// The schema publishes the method once, under [`SessionAttach`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add after_entry, window and defer_tool_output to SessionAttachParams and SessionObserveParams, unattended to SessionAttachParams, and resumed_after, earlier and missing to SessionAttachResponse, and remove SessionAttachQuery, SessionObserveQuery, SessionAttachAnswer, SessionAttachQueried, SessionObserveQueried, Service::attach_session_query and Service::observe_session_query.
pub struct SessionAttachQueried;

impl Method for SessionAttachQueried {
    const NAME: &'static str = SESSION_ATTACH;
    type Params = SessionAttachQuery;
    type Result = SessionAttachAnswer;
}

/// [`SESSION_OBSERVE`] as the daemon reads and answers it, as
/// [`SessionAttachQueried`] is for [`SESSION_ATTACH`]. The schema publishes
/// the method once, under [`SessionObserve`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): add after_entry, window and defer_tool_output to SessionAttachParams and SessionObserveParams, unattended to SessionAttachParams, and resumed_after, earlier and missing to SessionAttachResponse, and remove SessionAttachQuery, SessionObserveQuery, SessionAttachAnswer, SessionAttachQueried, SessionObserveQueried, Service::attach_session_query and Service::observe_session_query.
pub struct SessionObserveQueried;

impl Method for SessionObserveQueried {
    const NAME: &'static str = SESSION_OBSERVE;
    type Params = SessionObserveQuery;
    type Result = SessionAttachAnswer;
}

/// [`SHARED_SET`] as the daemon reads it, which [`crate::Client::request`]
/// sends whole: [`SharedSetQuery`], where [`SharedSet`] sends its
/// [`SharedSetParams`] alone. The schema publishes the method once, under
/// [`SharedSet`].
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): fold SharedSetQuery::replaces into SharedSetParams::Edit and remove SharedSetQuery, SharedSetQueried and SettingsService::shared_set_query.
pub struct SharedSetQueried;

impl Method for SharedSetQueried {
    const NAME: &'static str = SHARED_SET;
    type Params = SharedSetQuery;
    type Result = SharedItem;
}
