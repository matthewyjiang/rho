//! When the daemon pushes: once per session per waiting spell, for a
//! request a person must answer, unless it is answered within the grace
//! period.
//!
//! A session is in a waiting spell while any request it has open waits on
//! the person ([`wire::InputRequest::for_person`]): not one a session holds
//! (`held_by`). The spell starts when the first such request opens, the
//! moment the `input_requested` hook fires, or when a question a session
//! held comes back to the person as the holder's turn ends unanswered or
//! the holder goes. It ends once none is left, or once its push told no one,
//! as it reached no device or its request was answered first: then the next
//! request whose push has not gone starts another. The feed, which keeps the
//! session's open requests, decides each change under its own lock from the
//! requests open before and after and from whether the last push told anyone,
//! and names the request that started the spell, so nothing here can drift
//! from it, as while push is off. Only once push is on does [`due_for`] make
//! it a push.
//!
//! The push waits out the grace period first and goes only if the spell is
//! still the one under way and the request that started it is still open
//! and the person's: answered meanwhile, as at the desk, it never goes, and
//! a later spell, even on the same request, sends its own push instead. A
//! request opened later in the same spell sends nothing, unless that spell's
//! push tells no one. What the bot asks and what a turn asks have spells of
//! their own.

use rho_protocol::{self as wire, InputRequestId, PushContent, RequestPush, SessionId};

use rho_bot::asked_by_bot;

/// A push that is due once its grace period passes, if its spell is still
/// under way and its request still waits on the person then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Due {
    pub(crate) session: SessionId,
    pub(crate) request: InputRequestId,
    /// What the request asked ([`RequestPush::fingerprint`]); `None` for an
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
    /// What the machine's bot asks. It can wait for days, so its push replaces
    /// none about another request.
    Bot,
    Secret,
}

impl Category {
    pub(crate) fn aps(self) -> &'static str {
        match self {
            Self::Approval => "rho.approval",
            Self::Plan => "rho.plan",
            Self::Question | Self::Bot => "rho.question",
            Self::Secret => "rho.secret",
        }
    }
}

/// The push a spell that `request` started is due: built once the caller
/// knows push is on, off the feed's lock, as it fingerprints the ask.
pub(crate) fn due_for(session: &SessionId, request: &wire::InputRequest) -> Due {
    let (category, question, choices) = match &request.ask {
        // It shows a line of what a yes must be to all of, so it only opens
        // the app: the category, too, has no buttons.
        ask if asked_by_bot(ask).is_some() => (Category::Bot, "Needs you".to_owned(), None),
        wire::Ask::Approval(approval) => (
            Category::Approval,
            asked(approval),
            Some(vec!["Allow once".to_owned(), "Deny".to_owned()]),
        ),
        // No lock-screen choices: approving a plan names the permission
        // mode to carry it out in, which the person picks in the app.
        wire::Ask::PlanApproval(plan) => (Category::Plan, first_line(&plan.plan), None),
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
        fingerprint: super::fingerprint::of(&request.ask),
        category,
        question,
        choices,
    }
}

/// What an approval asks to do, then its reason when it has one, such as the
/// schedule a command will run on, then the text it sends to a session, which
/// comes last, as an agent writes it at any length.
fn asked(approval: &wire::ApprovalAsk) -> String {
    let mut asked = operation(&approval.operation);
    match first_line(&approval.reason).as_str() {
        "" => {}
        reason => asked.push_str(&format!(" ({reason})")),
    }
    if let wire::Operation::ControlSession {
        text: Some(sent), ..
    } = &approval.operation
    {
        asked.push_str(&format!(": {}", one_line(sent)));
    }
    asked
}

/// What an operation does, in a line. A network target names only its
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
        wire::Operation::UseTool { name, arguments } => {
            one_line(&format!("Run {name} with {arguments}"))
        }
        wire::Operation::AgentTool { title } => first_line(title),
        _ => String::new(),
    }
}

/// The first non-empty line of `text`, control characters made spaces.
fn first_line(text: &str) -> String {
    let mut lines = text.lines().map(str::trim);
    one_line(lines.find(|line| !line.is_empty()).unwrap_or_default())
}

/// All of `text` in one line, control characters made spaces.
fn one_line(text: &str) -> String {
    text.chars()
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
        let mut push = RequestPush::new(
            self.session.clone(),
            self.request,
            self.fingerprint.clone()?,
            title,
            &self.question,
        );
        if let Some(choices) = &self.choices {
            push = push.with_choices(choices.clone());
        }
        PushContent::Request(push).fit(rho_protocol::PUSH_CONTENT_MAX_BYTES)
    }
}

#[cfg(test)]
#[path = "trigger_tests.rs"]
mod tests;
