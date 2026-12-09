//! When the daemon pushes: once per session per waiting spell, for a
//! request a person must answer, unless it is answered within the grace
//! period.
//!
//! A session is in a waiting spell while any request it has open waits on
//! the person ([`wire::InputRequest::for_person`]): not one a session holds
//! (`held_by`). The spell starts when the first such request opens, the
//! moment the `input_requested` hook fires, or when a question a session
//! held comes back to the person as the holder's turn ends unanswered or
//! the holder goes, and ends once none is left. The feed,
//! which keeps the session's open requests, decides each change under its
//! own lock from the requests open before and after, and names the request
//! that started the spell, so nothing here can drift from it, as while push
//! is off. Only once push is on does [`due_for`] make it a push.
//!
//! The push waits out the grace period first and goes only if the spell is
//! still the one under way and the request that started it is still open
//! and the person's: answered meanwhile, as at the desk, it never goes, and
//! a later spell, even on the same request, sends its own push instead. A
//! request opened later in the same spell sends nothing.

use std::time::Duration;

use rho_protocol::{self as wire, InputRequestId, PushContent, SessionId};

/// The grace period unless `push.grace_secs` says otherwise.
//
// A guess: long enough for a person at the desk to answer before their
// phone buzzes, short enough that one away from it hears soon. To measure
// on the device (M7).
pub(crate) const DEFAULT_GRACE: Duration = Duration::from_secs(10);

/// A push that is due once its grace period passes, if its spell is still
/// under way and its request still waits on the person then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Due {
    pub(crate) session: SessionId,
    pub(crate) request: InputRequestId,
    /// What the request asked ([`PushContent::fingerprint`]); `None` for an
    /// ask JSON cannot hold, whose push then carries no sealed content.
    pub(crate) fingerprint: Option<rho_protocol::AskFingerprint>,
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

/// The push a spell that `request` started is due: built once the caller
/// knows push is on, off the feed's lock, as it fingerprints the ask.
pub(crate) fn due_for(session: &SessionId, request: &wire::InputRequest) -> Due {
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
        wire::Ask::SessionSecret(secret) => {
            (Category::Secret, format!("asks for {}", secret.name), None)
        }
        // An ask a newer protocol adds: say only that it needs the person.
        _ => (Category::Question, String::new(), None),
    };
    Due {
        session: session.clone(),
        request: request.id,
        fingerprint: ask_fingerprint(&request.ask),
        category,
        question,
        choices,
    }
}

/// The fingerprint of `ask` ([`wire::AskFingerprint`]): the unpadded
/// base64url of the first 16 bytes of the SHA-256 of `ask`'s JSON, every
/// object's keys sorted, no whitespace. The daemon makes it and, when an
/// answer echoes it, checks it; a device never computes it. `None` for an
/// ask JSON cannot hold, as one naming a path that is not UTF-8.
fn ask_fingerprint(ask: &wire::Ask) -> Option<wire::AskFingerprint> {
    use base64::Engine as _;
    use sha2::Digest as _;

    let value = serde_json::to_value(ask).ok()?;
    let canonical = serde_json::to_vec(&sorted(value)).ok()?;
    let digest = sha2::Sha256::digest(&canonical);
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&digest[..16]);
    Some(wire::AskFingerprint::new(token))
}

/// `value` with every object's keys in byte order, whatever order the map
/// keeps them in (`serde_json`'s `preserve_order`, which a dependency may
/// turn on, keeps insertion order).
fn sorted(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut entries: Vec<_> = map.into_iter().collect();
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            serde_json::Value::Object(
                entries
                    .into_iter()
                    .map(|(key, value)| (key, sorted(value)))
                    .collect(),
            )
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(sorted).collect())
        }
        other => other,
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
    /// `None` when even cut it does not, or the ask has no fingerprint.
    pub(crate) fn content(&self, title: &str) -> Option<PushContent> {
        let mut content = PushContent::new(
            self.session.clone(),
            self.request,
            self.fingerprint.clone()?,
            title,
            &self.question,
        );
        if let Some(choices) = &self.choices {
            content = content.with_choices(choices.clone());
        }
        content.fit(rho_protocol::PUSH_CONTENT_MAX_BYTES)
    }
}

#[cfg(test)]
#[path = "trigger_tests.rs"]
mod tests;
