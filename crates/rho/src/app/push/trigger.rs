//! When the daemon pushes: once per session per waiting spell, for a
//! request a person must answer, unless it is answered within the grace
//! period.
//!
//! A spell starts when a session with no request a person waits on opens
//! one ([`wire::InputRequest::for_person`]), the moment the
//! `input_requested` hook fires, or when a question a session held comes
//! back to the person ([`wire::SessionEvent::InputHolderChanged`] with no
//! holder), and ends once none is left
//! ([`wire::SessionEvent::InputResolved`]). The push waits out the grace
//! period first and goes only if the request that started the spell is
//! still open: answered meanwhile, as at the desk, it never goes. A request
//! opened later in the same spell sends nothing.

use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, PoisonError},
    time::Duration,
};

use rho_protocol::{self as wire, InputRequestId, PushContent, SessionId};

/// The grace period unless `push.grace_secs` says otherwise.
//
// A guess: long enough for a person at the desk to answer before their
// phone buzzes, short enough that one away from it hears soon. To measure
// on the device (M7).
pub(crate) const DEFAULT_GRACE: Duration = Duration::from_secs(10);

/// A push that is due once its grace period passes, if its request is
/// still open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Due {
    pub(crate) session: SessionId,
    pub(crate) request: InputRequestId,
    pub(crate) category: Category,
    /// What it shows once opened: the session's title and question are
    /// filled in by the caller, which knows the title.
    pub(crate) question: String,
    pub(crate) choices: Option<Vec<String>>,
}

/// The kind of request, as the notification's `category` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Category {
    Approval,
    Plan,
    Question,
    Secret,
}

impl Category {
    pub(crate) fn aps(self) -> &'static str {
        match self {
            Self::Approval => "rho.approval",
            Self::Plan => "rho.plan",
            Self::Question => "rho.question",
            Self::Secret => "rho.secret",
        }
    }
}

/// The sessions in a waiting spell, and the requests that keep each in it.
#[derive(Default)]
pub(crate) struct Spells {
    open: Mutex<HashMap<SessionId, HashSet<InputRequestId>>>,
}

/// A question held by a session that has come back to the person: the
/// request as it now stands, which [`Spells::follow_returned`] follows as
/// if it had just opened.
pub(crate) struct Returned<'a> {
    pub(crate) request: &'a wire::InputRequest,
}

impl Spells {
    /// Follows `events`, one change of `session`'s requests: the push that
    /// a new spell is due, if one started.
    pub(crate) fn follow(&self, session: &SessionId, events: &[wire::SessionEvent]) -> Option<Due> {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let mut due = None;
        for event in events {
            match event {
                wire::SessionEvent::InputRequested { request } if request.for_person() => {
                    let waiting = open.entry(session.clone()).or_default();
                    if waiting.is_empty() && due.is_none() {
                        due = Some(due_for(session, request));
                    }
                    waiting.insert(request.id);
                }
                wire::SessionEvent::InputResolved { id, .. } => {
                    if let Some(waiting) = open.get_mut(session) {
                        waiting.remove(id);
                        if waiting.is_empty() {
                            open.remove(session);
                        }
                    }
                }
                _ => {}
            }
        }
        // A request that opened and closed in this same change is gone.
        due.filter(|due| {
            open.get(session)
                .is_some_and(|waiting| waiting.contains(&due.request))
        })
    }

    /// Follows questions of `session` that a session held and gave back to
    /// the person, as `rho/session/event`'s `input_holder_changed` with no
    /// holder tells: each now waits on the person, as a question that
    /// opened theirs does, so the first starts a spell when none is under
    /// way. The push that spell is due, if one started.
    pub(crate) fn follow_returned(
        &self,
        session: &SessionId,
        returned: &[Returned<'_>],
    ) -> Option<Due> {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let mut due = None;
        for Returned { request } in returned {
            if !request.for_person() {
                continue;
            }
            let waiting = open.entry(session.clone()).or_default();
            if waiting.is_empty() && due.is_none() {
                due = Some(due_for(session, request));
            }
            waiting.insert(request.id);
        }
        due
    }

    /// Whether `request` still keeps `session` waiting.
    pub(crate) fn still_open(&self, session: &SessionId, request: InputRequestId) -> bool {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(session)
            .is_some_and(|waiting| waiting.contains(&request))
    }

    /// Forgets `session`, as when it unloads with requests open.
    pub(crate) fn forget(&self, session: &SessionId) {
        self.open
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(session);
    }
}

/// The push a spell `request` starts is due.
fn due_for(session: &SessionId, request: &wire::InputRequest) -> Due {
    let (category, question, choices) = match &request.ask {
        wire::Ask::Approval(approval) => (
            Category::Approval,
            operation(&approval.operation),
            Some(vec!["Allow once".to_owned(), "Deny".to_owned()]),
        ),
        wire::Ask::PlanApproval(plan) => (
            Category::Plan,
            first_line(&plan.plan),
            Some(vec!["Approve".to_owned(), "Keep planning".to_owned()]),
        ),
        wire::Ask::Question(question) => (
            Category::Question,
            std::iter::once(&question.title)
                .chain(question.questions.iter().map(|asked| &asked.prompt))
                .find(|text| !text.trim().is_empty())
                .map(|text| first_line(text))
                .unwrap_or_default(),
            None,
        ),
        wire::Ask::Secret(secret) => (
            Category::Secret,
            format!("{} asks for {}", secret.server, secret.name),
            None,
        ),
        // An ask a newer protocol adds: say only that it needs the person.
        _ => (Category::Question, String::new(), None),
    };
    Due {
        session: session.clone(),
        request: request.id,
        category,
        question,
        choices,
    }
}

/// What an approval asks to do, in a line. A network target names only its
/// host: a URL's userinfo and query can hold tokens.
fn operation(operation: &wire::Operation) -> String {
    match operation {
        wire::Operation::ReadPath { path, .. } => format!("Read {}", path.display()),
        wire::Operation::WritePath { path, .. } => format!("Write {}", path.display()),
        wire::Operation::DiscoverInstructions { path, .. } => {
            format!("Read instructions in {}", path.display())
        }
        wire::Operation::RunProcess {
            program,
            args,
            shell_command,
            ..
        } => match shell_command {
            Some(command) => format!("Run {}", first_line(command)),
            None => {
                let mut command = program.display().to_string();
                for arg in args {
                    command.push(' ');
                    command.push_str(arg);
                }
                format!("Run {}", first_line(&command))
            }
        },
        wire::Operation::Network { url } => match url
            .as_deref()
            .and_then(|url| url::Url::parse(url).ok())
            .and_then(|url| url.host_str().map(str::to_owned))
        {
            Some(host) => format!("Reach {host}"),
            None => "Reach the network".to_owned(),
        },
        wire::Operation::LoadSkill { name, .. } => format!("Load skill {name}"),
        wire::Operation::ControlSession { workspace, .. } => {
            format!("Act on a session in {}", workspace.display())
        }
        wire::Operation::AgentTool { title } => first_line(title),
        _ => String::new(),
    }
}

/// The first non-empty line of `text`, control characters made spaces.
fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

impl Due {
    /// The content to seal, titled `title`, cut to fit a notification;
    /// `None` when even cut it does not.
    pub(crate) fn content(&self, title: &str) -> Option<PushContent> {
        let mut content =
            PushContent::new(self.session.as_str(), self.request.0, title, &self.question);
        if let Some(choices) = &self.choices {
            content = content.with_choices(choices.clone());
        }
        content.fit(rho_protocol::PUSH_CONTENT_MAX_BYTES)
    }
}

#[cfg(test)]
#[path = "trigger_tests.rs"]
mod tests;
