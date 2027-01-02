//! The methods whose params or result carry more than their types could take
//! in a minor, each under a marker of its own that sends or reads them
//! whole.

use super::*;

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

/// [`SESSION_PROMPT`] as the daemon reads it, which
/// [`crate::Client::request`] sends whole: [`SessionPromptQuery`], where
/// [`SessionPrompt`] sends its [`SessionPromptParams`] alone. The schema
/// publishes the method once, under [`SessionPrompt`].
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
    type Result = SessionPromptResponse;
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
