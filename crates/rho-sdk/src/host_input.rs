use std::{collections::BTreeMap, fmt};

use tokio::sync::{mpsc, oneshot};

use crate::{CancellationToken, Error, HostInputId};

use serde_json::Value;

/// One selectable answer in a host question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostChoice {
    value: String,
    label: String,
    description: Option<String>,
}

impl HostChoice {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            description: None,
        }
    }

    /// Add short supporting text that hosts may show below the choice label.
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }
}

/// Selection mode for a host question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SelectionMode {
    One,
    Many,
}

/// How a host should apply a question's default value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum DefaultSelection {
    /// Pre-select the default answer.
    #[default]
    Selected,
    /// Focus the default choice without selecting it. Hosts may mark it as
    /// recommended so the user still confirms consciously.
    Focused,
}

/// One structured question presented by a host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostQuestion {
    id: String,
    prompt: String,
    header: Option<String>,
    choices: Vec<HostChoice>,
    selection: SelectionMode,
    allow_other: bool,
    help: Option<String>,
    default: Option<Value>,
    default_selection: DefaultSelection,
    required: bool,
}

impl HostQuestion {
    /// Creates a question offering `choices` under `selection`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidHostResponse`] if `id` is blank, `choices` is
    /// empty, or two choices share a value.
    pub fn new(
        id: impl Into<String>,
        prompt: impl Into<String>,
        choices: Vec<HostChoice>,
        selection: SelectionMode,
    ) -> Result<Self, Error> {
        let id = id.into();
        if id.trim().is_empty() {
            return Err(Error::InvalidHostResponse {
                message: "host question ID must not be empty".into(),
            });
        }
        if choices.is_empty() {
            return Err(Error::InvalidHostResponse {
                message: format!("host question '{id}' must have at least one choice"),
            });
        }
        let mut values = std::collections::BTreeSet::new();
        if choices.iter().any(|choice| !values.insert(&choice.value)) {
            return Err(Error::InvalidHostResponse {
                message: format!("host question '{id}' choice values must be unique"),
            });
        }
        Ok(Self {
            id,
            prompt: prompt.into(),
            header: None,
            choices,
            selection,
            allow_other: false,
            help: None,
            default: None,
            default_selection: DefaultSelection::Selected,
            required: true,
        })
    }

    pub fn allow_other(mut self) -> Self {
        self.allow_other = true;
        self
    }

    /// Very short label hosts may show in place of the full prompt where
    /// space is tight, such as a question tab.
    pub fn with_header(mut self, header: impl Into<String>) -> Self {
        self.header = Some(header.into());
        self
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub fn with_default_value(mut self, default: Value) -> Self {
        self.default = Some(default);
        self
    }

    /// Control whether the default value pre-selects or only focuses the choice.
    pub fn with_default_selection(mut self, selection: DefaultSelection) -> Self {
        self.default_selection = selection;
        self
    }

    pub fn optional(mut self) -> Self {
        self.required = false;
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn prompt(&self) -> &str {
        &self.prompt
    }

    pub fn header(&self) -> Option<&str> {
        self.header.as_deref()
    }

    pub fn choices(&self) -> &[HostChoice] {
        &self.choices
    }

    pub fn selection(&self) -> SelectionMode {
        self.selection
    }

    pub fn permits_other(&self) -> bool {
        self.allow_other
    }

    pub fn help(&self) -> Option<&str> {
        self.help.as_deref()
    }

    pub fn default_value(&self) -> Option<&Value> {
        self.default.as_ref()
    }

    pub fn default_selection(&self) -> DefaultSelection {
        self.default_selection
    }

    pub fn is_required(&self) -> bool {
        self.required
    }
}

/// Typed questionnaire request emitted by an SDK run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostInputRequest {
    id: HostInputId,
    title: String,
    reason: Option<String>,
    questions: Vec<HostQuestion>,
    /// The fallback answers, with the reason the asker gave, if any.
    timeout_fallback: Option<(HostInputResponse, Option<String>)>,
    user_only: bool,
}

impl HostInputRequest {
    /// Creates a questionnaire with a fresh request ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidHostResponse`] if `questions` is empty or two
    /// questions share an ID.
    pub fn questionnaire(
        title: impl Into<String>,
        questions: Vec<HostQuestion>,
    ) -> Result<Self, Error> {
        if questions.is_empty() {
            return Err(Error::InvalidHostResponse {
                message: "host questionnaire must contain at least one question".into(),
            });
        }
        let mut ids = std::collections::BTreeSet::new();
        if questions.iter().any(|question| !ids.insert(&question.id)) {
            return Err(Error::InvalidHostResponse {
                message: "host questionnaire question IDs must be unique".into(),
            });
        }
        Ok(Self {
            id: HostInputId::new(),
            title: title.into(),
            reason: None,
            questions,
            timeout_fallback: None,
            user_only: false,
        })
    }

    /// Says why the questionnaire asks, for a host to show beside its
    /// title: the context whoever answers needs to choose. A blank `reason`
    /// leaves the request without one.
    #[must_use]
    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        let reason = reason.into();
        self.reason = (!reason.trim().is_empty()).then_some(reason);
        self
    }

    /// Why the questionnaire asks ([`Self::with_reason`]), if it says.
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }

    /// Marks the request as one only the user may answer. A host must not
    /// let anything else answer it on the user's behalf, such as another
    /// agent or session that may answer the host's other questions: use it
    /// when the asker takes any answer as the user's consent, as an MCP
    /// server's elicitation does.
    #[must_use]
    pub fn user_only(mut self) -> Self {
        self.user_only = true;
        self
    }

    /// Whether only the user may answer the request ([`Self::user_only`]).
    pub fn is_user_only(&self) -> bool {
        self.user_only
    }

    /// Offer explicit fallback answers for a safe, reversible decision. Hosts
    /// decide whether and when to use them; defaults never authorize a timeout.
    /// Never use this for permissions or other authorization.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidHostResponse`] if `response` does not answer
    /// this questionnaire or `reason` is blank.
    pub fn with_timeout_fallback(
        mut self,
        mut response: HostInputResponse,
        reason: impl Into<String>,
    ) -> Result<Self, Error> {
        self.validate_answers(&response)?;
        let reason = reason.into();
        if reason.trim().is_empty() {
            return Err(Error::InvalidHostResponse {
                message: "timeout fallback reason must not be empty".into(),
            });
        }
        response.source = HostInputSource::TimeoutFallback;
        self.timeout_fallback = Some((response, Some(reason)));
        Ok(self)
    }

    /// Like [`Self::with_timeout_fallback`], for an asker that gives no
    /// reason: [`Self::timeout_reason`] is `None`, and a host that shows the
    /// fallback describes its answers itself.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidHostResponse`] if `response` does not answer
    /// this questionnaire.
    ///
    /// # Next major
    ///
    /// NEXT_MAJOR(rho-sdk): take the reason of with_timeout_fallback as an Option and remove with_timeout_fallback_without_reason
    ///
    /// [`Self::with_timeout_fallback`] requires a reason, and changing its
    /// argument type would break callers, so a fallback without one has its
    /// own builder until a major.
    pub fn with_timeout_fallback_without_reason(
        mut self,
        mut response: HostInputResponse,
    ) -> Result<Self, Error> {
        self.validate_answers(&response)?;
        response.source = HostInputSource::TimeoutFallback;
        self.timeout_fallback = Some((response, None));
        Ok(self)
    }

    /// Validated answers a host may submit after its own inactivity deadline.
    /// The fallback stands on its own: [`Self::timeout_reason`] may be `None`.
    pub fn timeout_fallback(&self) -> Option<&HostInputResponse> {
        self.timeout_fallback.as_ref().map(|(response, _)| response)
    }

    /// Why the asker offers the fallback; `None` without a fallback, and for
    /// one offered [without a reason](Self::with_timeout_fallback_without_reason).
    pub fn timeout_reason(&self) -> Option<&str> {
        self.timeout_fallback.as_ref()?.1.as_deref()
    }

    pub fn id(&self) -> &HostInputId {
        &self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn questions(&self) -> &[HostQuestion] {
        &self.questions
    }

    /// Checks that `response` answers this questionnaire.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidHostResponse`] if the response names an unknown
    /// question, misses a required one, has the wrong answer count, repeats an
    /// answer, picks an unknown choice where "other" is not allowed, or claims
    /// to be a timeout fallback the request did not offer.
    pub fn validate(&self, response: &HostInputResponse) -> Result<(), Error> {
        if response.source == HostInputSource::TimeoutFallback
            && self.timeout_fallback() != Some(response)
        {
            return Err(Error::InvalidHostResponse {
                message: "timeout response must match the request's explicit fallback".into(),
            });
        }
        self.validate_answers(response)
    }

    fn validate_answers(&self, response: &HostInputResponse) -> Result<(), Error> {
        if let Some(question_id) = response
            .answers
            .keys()
            .find(|id| !self.questions.iter().any(|question| &question.id == *id))
        {
            let asked: Vec<String> = self
                .questions
                .iter()
                .map(|question| format!("'{}'", question.id))
                .collect();
            return Err(Error::InvalidHostResponse {
                message: format!(
                    "host response contains unknown question '{question_id}'; it asks {}",
                    asked.join(", ")
                ),
            });
        }
        for question in &self.questions {
            let Some(answers) = response.answers.get(&question.id) else {
                if question.required {
                    return Err(Error::InvalidHostResponse {
                        message: format!("host response is missing question '{}'", question.id),
                    });
                }
                continue;
            };
            if (answers.is_empty() && question.required)
                || (question.selection == SelectionMode::One && answers.len() > 1)
            {
                return Err(Error::InvalidHostResponse {
                    message: format!("invalid answer count for question '{}'", question.id),
                });
            }
            let mut unique = std::collections::BTreeSet::new();
            for answer in answers {
                if !unique.insert(answer) {
                    return Err(Error::InvalidHostResponse {
                        message: format!("duplicate answer for question '{}'", question.id),
                    });
                }
                let known = question
                    .choices
                    .iter()
                    .any(|choice| choice.value == *answer);
                if !known && !question.allow_other {
                    let offered: Vec<String> = question
                        .choices
                        .iter()
                        .map(|choice| format!("'{}'", choice.value))
                        .collect();
                    return Err(Error::InvalidHostResponse {
                        message: format!(
                            "unknown answer '{answer}' for question '{}'; it takes no text of its own, only one of {}",
                            question.id,
                            offered.join(", ")
                        ),
                    });
                }
            }
        }
        Ok(())
    }
}

/// Origin of host answers. Only [`Self::User`] is the user's: neither a
/// timeout fallback nor another session's or an agent's answer is user
/// authorization.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HostInputSource {
    #[default]
    User,
    TimeoutFallback,
    /// Another agent session answered, as the session that started the
    /// asking one may answer its questions. Never answers a request that is
    /// [`HostInputRequest::is_user_only`].
    Session,
    /// An agent outside any session answered, as an MCP client of
    /// `rho mcp serve` may answer the questions of a session it may drive.
    /// Never answers a request that is [`HostInputRequest::is_user_only`].
    Agent,
}

/// Why a host answered a host input request without answers.
///
/// Hosts send one through [`crate::Run::request_refuse`]; the asking tool
/// receives [`crate::Error::HostInputRefused`] and decides how to carry on,
/// for example by failing its call so the model can continue without it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HostInputRefusal {
    /// The user explicitly declined to answer.
    Declined,
    /// The user dismissed the request without choosing.
    Dismissed,
    /// No user was there to answer.
    Unattended,
}

/// Structured host answers keyed by question ID, with their origin.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostInputResponse {
    answers: BTreeMap<String, Vec<String>>,
    source: HostInputSource,
}

impl HostInputResponse {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn answer(
        mut self,
        question_id: impl Into<String>,
        values: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.answers.insert(
            question_id.into(),
            values.into_iter().map(Into::into).collect(),
        );
        self
    }

    pub fn answers(&self) -> &BTreeMap<String, Vec<String>> {
        &self.answers
    }

    pub fn source(&self) -> HostInputSource {
        self.source
    }

    /// Preserve provenance while adapting host answers. Timeout responses are
    /// accepted only when they exactly match the request's explicit fallback.
    pub fn with_source(mut self, source: HostInputSource) -> Self {
        self.source = source;
        self
    }
}

pub(crate) struct HostInputEnvelope {
    pub(crate) request: HostInputRequest,
    pub(crate) response: oneshot::Sender<Result<HostInputResponse, Error>>,
}

#[derive(Clone)]
pub(crate) struct HostInputRequester {
    sender: mpsc::Sender<HostInputEnvelope>,
    cancellation: CancellationToken,
}

impl HostInputRequester {
    pub(crate) fn new(
        sender: mpsc::Sender<HostInputEnvelope>,
        cancellation: CancellationToken,
    ) -> Self {
        Self {
            sender,
            cancellation,
        }
    }

    pub(crate) async fn request(
        &self,
        request: HostInputRequest,
    ) -> Result<HostInputResponse, Error> {
        let (response, receiver) = oneshot::channel();
        tokio::select! {
            result = self.sender.send(HostInputEnvelope { request, response }) => {
                result.map_err(|_| Error::Interrupted {
                    message: "run stopped accepting host input requests".into(),
                    source: None,
                })?;
            }
            () = self.cancellation.cancelled() => return Err(Error::Cancelled),
        }
        tokio::select! {
            result = receiver => result.map_err(|_| Error::Interrupted {
                message: "host input request was dropped without a response".into(),
                source: None,
            })?,
            () = self.cancellation.cancelled() => Err(Error::Cancelled),
        }
    }
}

impl fmt::Debug for HostInputRequester {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HostInputRequester")
            .field("cancelled", &self.cancellation.is_cancelled())
            .finish_non_exhaustive()
    }
}

pub(crate) fn channel(
    capacity: usize,
    cancellation: CancellationToken,
) -> (HostInputRequester, mpsc::Receiver<HostInputEnvelope>) {
    let (sender, receiver) = mpsc::channel(capacity);
    (HostInputRequester::new(sender, cancellation), receiver)
}

#[cfg(test)]
#[path = "host_input_tests.rs"]
mod tests;
