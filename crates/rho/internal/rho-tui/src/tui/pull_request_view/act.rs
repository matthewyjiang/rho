//! What a person does to a pull request in `/pr`, and how the daemon is asked
//! to.

use crate::tui::daemon_failure::ask;
use std::sync::Arc;

use rho_protocol::{
    methods::{ForgeAct, SessionPullRequestLink, SessionPullRequestUnlink},
    ForgeActParams, ForgePullRequestAction, PullRequestId, PullRequestRead, PullRequestState,
    PullRequestTarget, SessionId, SessionPullRequestLinkParams, SessionPullRequestUnlinkParams,
};

use super::super::pull_requests::{Answer, Subject};
use rho_daemon_link::daemon_client::Daemon;

/// One act, on the pull request it names whatever the view shows by then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::tui) enum Act {
    /// Link what the person typed after `/pr`.
    Link(String),
    Unlink {
        id: PullRequestId,
        url: String,
        /// The session to unlink it from; none for the one `/pr` is of.
        from: Option<SessionId>,
    },
    /// Have the forge do `action`.
    Forge {
        id: PullRequestId,
        /// How to show it again after.
        target: PullRequestTarget,
        action: ForgePullRequestAction,
        /// What the person saw of its heads, for a merge
        /// ([`ForgeActParams::seen`]).
        seen: Option<String>,
    },
}

/// How an act ended.
#[derive(Debug)]
pub(in crate::tui) struct Ended {
    pub(in crate::tui) act: Act,
    /// Whose pull requests `answer` and `linked` are.
    pub(in crate::tui) subject: Subject,
    /// How often the daemon had told of the followed session's set when it
    /// was sent.
    pub(in crate::tui) told: u64,
    /// What happened, or why it did not.
    pub(in crate::tui) said: Result<String, String>,
    /// The pull requests after it, when the daemon could still say.
    pub(in crate::tui) answer: Option<Answer>,
    /// The pull request it linked.
    pub(in crate::tui) linked: Option<PullRequestId>,
}

impl Act {
    /// What it does, after `could not`.
    pub(super) fn verb(&self) -> String {
        match self {
            Self::Link(text) => format!("link {text}"),
            Self::Unlink { id, .. } => format!("unlink #{}", id.number),
            Self::Forge { id, action, .. } => {
                let number = id.number;
                match action {
                    ForgePullRequestAction::Comment { .. } => format!("comment on #{number}"),
                    ForgePullRequestAction::Ready => format!("mark #{number} ready"),
                    ForgePullRequestAction::Draft => format!("turn #{number} into a draft"),
                    ForgePullRequestAction::Merge { .. } => format!("merge #{number}"),
                    // `/pr` asks for no other.
                    _ => format!("change #{number}"),
                }
            }
        }
    }

    /// Says that it is under way.
    pub(super) fn doing(&self) -> String {
        match self {
            Self::Link(text) => format!("linking {text}"),
            Self::Unlink { id, .. } => format!("unlinking #{}", id.number),
            Self::Forge { id, action, .. } => {
                let number = id.number;
                match action {
                    ForgePullRequestAction::Comment { .. } => format!("commenting on #{number}"),
                    ForgePullRequestAction::Merge { .. } => format!("merging #{number}"),
                    _ => format!("changing #{number}"),
                }
            }
        }
    }

    /// Does it, and reads the pull requests again.
    pub(super) async fn run(self, daemon: Arc<Daemon>, subject: Subject, told: u64) -> Ended {
        let could_not = |why| format!("could not {}: {why}", self.verb());
        let unopened = || could_not("send a message first".to_owned());
        let asked = subject.clone();
        let (said, answer, linked) = match (&self, subject) {
            (Self::Link(_) | Self::Unlink { .. }, Subject::Folder(_)) => {
                (Err(unopened()), None, None)
            }
            (Self::Link(text), Subject::Session(session)) => {
                let params = SessionPullRequestLinkParams::new(session, text);
                match ask::<SessionPullRequestLink>(&daemon, &params).await {
                    Ok(linked) => (
                        Ok(format!("linked #{}", linked.pull_request.number)),
                        Some(Answer::of(linked.pull_requests)),
                        Some(linked.pull_request),
                    ),
                    Err(error) => (Err(could_not(error.to_string())), None, None),
                }
            }
            (Self::Unlink { id, url, .. }, Subject::Session(session)) => {
                let params = SessionPullRequestUnlinkParams::new(session, url);
                match ask::<SessionPullRequestUnlink>(&daemon, &params).await {
                    Ok(unlinked) => (
                        Ok(format!("unlinked #{}", id.number)),
                        Some(Answer::of(unlinked.pull_requests)),
                        None,
                    ),
                    Err(error) => (Err(could_not(error.to_string())), None, None),
                }
            }
            (
                Self::Forge {
                    id,
                    target,
                    action,
                    seen,
                },
                subject,
            ) => {
                let params =
                    ForgeActParams::new(id.clone(), action.clone()).with_seen(seen.clone());
                let acted = ask::<ForgeAct>(&daemon, &params).await;
                // Also when the forge refused: a push since may be why.
                let answer = subject
                    .show(&daemon, target.clone(), PullRequestRead::Fresh)
                    .await
                    .ok()
                    .flatten();
                let said = match acted {
                    Ok(_) => Ok(done(id.number, action, answer.as_ref())),
                    Err(error) => Err(could_not(error.to_string())),
                };
                (said, answer, None)
            }
        };
        Ended {
            act: self,
            subject: asked,
            told,
            said,
            answer,
            linked,
        }
    }
}

/// What the forge did, as `answer` shows the pull request since.
fn done(number: u32, action: &ForgePullRequestAction, answer: Option<&Answer>) -> String {
    let state = answer
        .and_then(|answer| answer.detail.as_ref())
        .map(|detail| detail.summary.state);
    match action {
        ForgePullRequestAction::Comment { .. } => format!("commented on #{number}"),
        ForgePullRequestAction::Ready => format!("#{number} is ready for review"),
        ForgePullRequestAction::Draft => format!("#{number} is a draft"),
        ForgePullRequestAction::Merge { .. } if state == Some(PullRequestState::Merged) => {
            format!("merged #{number}")
        }
        // A forge may take a merge and do it later, as a merge queue does.
        ForgePullRequestAction::Merge { .. } => {
            format!("merge of #{number} accepted, not merged yet")
        }
        _ => format!("changed #{number}"),
    }
}
