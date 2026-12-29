//! What a notification card is about, typed: its stable id, how urgently it
//! wants the reader, its subject, and one item per event it tells of. The
//! daemon sends it beside the card's event
//! ([`crate::SessionEventEnvelope::notification`]), so a client can draw
//! chips, fold routine cards and open what a card is about without parsing
//! [`super::NotificationCard`]'s display strings.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::NotificationTone;
use crate::methods::{DaemonId, PullRequestId, Resolution, SessionId};

/// Identifies one notification card within a session's conversation: the
/// same on every replay of it, live, after a reattach, and after a daemon
/// restart. A fork keeps the ids of the cards it copies.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct NotificationId(String);

impl NotificationId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for NotificationId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// The typed side of one notification card.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): fold NotificationInfo's id, urgency, subject, items, answers and resolution into NotificationCard and remove SessionEventEnvelope::notification.
///
/// `NotificationCard` has only public fields and is not
/// `#[non_exhaustive]`, so a field is a major change; until then this rides
/// beside the card's event. Saved cards already store these fields flat
/// beside the card's own, as `NotificationCard` will hold them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct NotificationInfo {
    pub id: NotificationId,
    /// What the card asks of the reader: that of its most urgent item
    /// ([`NotificationItem::urgency`]).
    pub urgency: NotificationUrgency,
    /// What the card as a whole is about.
    pub subject: NotificationSubject,
    /// One per event the card tells of, in the card's order. Rho sends at
    /// least one.
    pub items: Vec<NotificationItem>,
    /// What was answered, on a [`NotificationSubject::Answer`] card, in the
    /// order to show it. Several may share a question, as the controls in
    /// one section of a surface do, so it is no key. Empty on every other
    /// card, for a question that was declined, dismissed or left blank, and
    /// on a card from, or saved by, a daemon built before cards had it: show
    /// the card's title and body then.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<NotificationAnswer>,
    /// How the question closed, when [`Self::answers`] are not a person's:
    /// another session's ([`Resolution::AnsweredBySession`]), an outside
    /// agent's ([`Resolution::AnsweredByAgent`]), or the fallback the asker
    /// gave ([`Resolution::TimedOut`]). Absent beside a person's answers.
    /// Show answers with any value here, an unknown one too, as not the
    /// person's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
}

impl NotificationInfo {
    /// Builds it from its fields, without [`Self::answers`] and
    /// [`Self::resolution`].
    pub fn new(
        id: NotificationId,
        urgency: NotificationUrgency,
        subject: NotificationSubject,
        items: Vec<NotificationItem>,
    ) -> Self {
        Self {
            id,
            urgency,
            subject,
            items,
            answers: Vec::new(),
            resolution: None,
        }
    }

    /// The same, telling of `answers`.
    pub fn with_answers(mut self, answers: Vec<NotificationAnswer>) -> Self {
        self.answers = answers;
        self
    }

    /// The same, whose question closed as `resolution` says; `None` when a
    /// person answered it.
    pub fn with_resolution(mut self, resolution: Option<Resolution>) -> Self {
        self.resolution = resolution;
        self
    }
}

/// One answer a notification card tells of. Both texts are plain text, not
/// Markdown, and whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct NotificationAnswer {
    /// What was asked; absent when nothing says, as for a button that stands
    /// alone on a surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// What was chosen or typed, as text to show, which may run to several
    /// lines. Several choices are joined with `, `. On a surface it may start
    /// with the control's own label, `Version: 3.4`, and says of a password
    /// only that it was filled in.
    pub reply: String,
}

impl NotificationAnswer {
    /// Builds it from each of its fields.
    pub fn new(question: Option<String>, reply: impl Into<String>) -> Self {
        Self {
            question,
            reply: reply.into(),
        }
    }
}

/// One event a notification card tells of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct NotificationItem {
    pub outcome: NotificationOutcome,
    /// What this event asks of the reader, by the policy that gives the
    /// card its [`NotificationInfo::urgency`], so a card that bundles a
    /// routine event with an urgent one can tell them apart. A daemon built
    /// before items had it leaves it out, which reads as
    /// [`NotificationUrgency::Unknown`]: show such an item, like one whose
    /// urgency this crate does not know, as urgent as its card.
    #[serde(
        default = "NotificationUrgency::unknown",
        skip_serializing_if = "NotificationUrgency::is_unknown"
    )]
    pub urgency: NotificationUrgency,
    /// How this event reads, which picks its accent color, by the policy
    /// that gives the card its tone, so a card's rows can each take their
    /// own event's color. A daemon built before items had it leaves it out,
    /// which reads as [`NotificationTone::Unknown`]: show such an item, like
    /// one whose tone this crate does not know, in its card's tone.
    #[serde(
        default = "NotificationTone::unknown",
        skip_serializing_if = "NotificationTone::is_unknown"
    )]
    pub tone: NotificationTone,
    /// What this event is about, which may be narrower than the card's.
    pub subject: NotificationSubject,
    /// The event in words, one line of plain text.
    pub text: String,
}

impl NotificationItem {
    /// Builds it from each of its fields.
    pub fn new(
        outcome: NotificationOutcome,
        urgency: NotificationUrgency,
        tone: NotificationTone,
        subject: NotificationSubject,
        text: impl Into<String>,
    ) -> Self {
        Self {
            outcome,
            urgency,
            tone,
            subject,
            text: text.into(),
        }
    }
}

/// What a notification card, or one of its items, is about. Protocol minors
/// may add kinds.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum NotificationSubject {
    /// A pull request, and where to open it.
    PullRequest { id: PullRequestId, url: String },
    /// Another session, such as one this session started.
    Session { id: SessionId },
    /// A subagent run, by its run id, as [`crate::BackgroundItem::Subagent`]
    /// names it.
    Subagent {
        run: String,
        /// The subagent's own session, when the daemon knew it: the Rho
        /// session a Rho run writes, or the one a run on Claude Code or
        /// Antigravity was recorded under.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<SessionId>,
    },
    /// A workflow run, by its run id, as [`crate::BackgroundItem::Workflow`]
    /// names it.
    Workflow { run: String },
    /// A background process, by its [`crate::SessionProcess::id`].
    Process { id: String },
    /// A trigger, by its [`crate::Trigger::name`], whose prompt this is.
    Trigger { name: String },
    /// The project's hooks file, which the session did not load because
    /// nobody chose whether Rho trusts projects' hooks: `rho/hooks/trust/set`
    /// chooses. Such a card is for the person alone; no model reads it.
    ProjectHooks,
    /// How something the machine's bot asked its person ended
    /// ([`crate::Operation::Bot`]). Such a card is for the person alone; no
    /// model reads it.
    BotApproval {
        /// The session a yes started, by its id on the machine it is on;
        /// absent when it started none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<SessionId>,
        /// The linked machine `session` is on; absent when it is on the
        /// bot's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        machine: Option<DaemonId>,
    },
    /// The answer to something the session asked without waiting: a question
    /// of its own, or a surface it showed. The card's title says what,
    /// and [`NotificationInfo::answers`] each question with its reply.
    Answer,
    /// Rho reminded the machine's bot that it sent nothing in its turn. The
    /// card is about the bot's work: a person need not see it. In the bot's
    /// Rho chat, silence after it is the bot's decision, so a client shows no
    /// unsent text of that turn, unless the person joined it later.
    Reminder,
    /// Something none of the other kinds names.
    Other,
    /// A kind a newer daemon sends.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

/// What a notification card, or one of its items, asks of the reader.
/// Protocol minors may add values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NotificationUrgency {
    /// The reader should act: a question or approval waits, or something
    /// failed in a way that needs a fix.
    NeedsYou,
    /// Worth a look: work finished, a pull request moved.
    Notable,
    /// Progress, and work stopped before it finished; safe to fold away.
    Routine,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

impl NotificationUrgency {
    /// What an item that names no urgency reads as.
    fn unknown() -> Self {
        Self::Unknown
    }

    /// An `Unknown` item urgency is left off the wire, so it reads back the
    /// same. Daemons never send it.
    fn is_unknown(&self) -> bool {
        *self == Self::Unknown
    }
}

impl NotificationTone {
    /// What an item that names no tone reads as.
    fn unknown() -> Self {
        Self::Unknown
    }

    /// An `Unknown` item tone is left off the wire, so it reads back the
    /// same. Daemons never send it.
    fn is_unknown(&self) -> bool {
        *self == Self::Unknown
    }
}

/// What happened in one notification item, for a client's icon or label;
/// [`NotificationItem::text`] says it in words. Protocol minors may add
/// values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NotificationOutcome {
    /// Progress from work still under way, such as a subagent's message.
    Update,
    /// Another session waits for an answer to its question.
    Question,
    /// A subagent asks its parent to act before it goes on.
    ActionRequested,
    /// Still running.
    Running,
    /// Finished as it should: a run succeeded, a process exited 0.
    Completed,
    /// Failed: a run's error, a process's non-zero exit.
    Failed,
    /// A process never started.
    FailedToStart,
    /// A process exited without an exit code.
    Exited,
    /// Stopped before it finished: by someone, or, for a subagent, by the
    /// daemon stopping.
    Stopped,
    /// Someone cancelled the turn.
    Cancelled,
    /// It ran past its time limit and was stopped.
    TimedOut,
    /// The daemon stopped while it ran.
    Interrupted,
    /// The model's answer was cut off at its output limit.
    CutOff,
    /// The model refused.
    Refused,
    /// The turn reached its step limit before the model answered.
    OutOfSteps,
    /// A session that reports to the session that started it reported:
    /// its card's label says what (done, needs a decision, blocked).
    Reported,
    /// A session that reports to the session that started it stopped, with
    /// nothing left to wake it, without reporting.
    Unreported,
    /// A pull request's head moved.
    NewCommits,
    /// A pull request's checks failed, or finished with some failing.
    ChecksFailed,
    /// A pull request's checks all passed.
    ChecksPassed,
    /// Every check of a pull request finished, none failing.
    ChecksFinished,
    /// A pull request has new comments or reviews.
    NewComments,
    /// A pull request's branch conflicts with its base.
    MergeConflict,
    /// A pull request merged.
    Merged,
    /// Closed without merging.
    Closed,
    /// Rho stopped watching a pull request that kept getting comment-only
    /// updates.
    WatchStopped,
    /// The session did not load something that waits for a person's choice.
    NotLoaded,
    /// Rho stopped watching a pull request it could not read.
    Unreadable,
    /// A value a newer daemon sends that this crate does not know; daemons
    /// never send it.
    #[serde(other)]
    #[schemars(extend("x-rho-other" = true))]
    Unknown,
}

#[cfg(test)]
#[path = "notification_info_tests.rs"]
mod tests;
