use std::sync::Arc;

use tokio::sync::mpsc;

use crate::{
    event::{RunOutcome, StopReason},
    model::{ContentBlock, Message, ModelUsage},
    session::{SessionCore, SessionState},
    Error, Retryability, RunEvent,
};

pub(super) async fn complete(
    core: &SessionCore,
    history: Vec<Message>,
    content: Vec<ContentBlock>,
    usage: ModelUsage,
    reason: StopReason,
    events: &mpsc::Sender<RunEvent>,
) -> Result<RunOutcome, Error> {
    let revision = core.commit(history)?;
    let outcome = RunOutcome::new(content, usage, reason, revision);
    core.set_state(SessionState::Completed);
    send_terminal(
        events,
        RunEvent::Completed {
            outcome: outcome.clone(),
        },
    )
    .await;
    Ok(outcome)
}

/// Cooperative terminal outcome that commits recoverable candidate history.
pub(super) enum TerminalKind {
    Cancelled,
    Failed(Error),
}

/// Commit candidate history after a cooperative terminal outcome.
///
/// Cancel and failure share one path: bump the revision, emit the matching
/// terminal event, and return the terminal error. `Cancelled` and `Failed`
/// both carry the new revision on the event.
pub(super) async fn commit_terminal_history(
    core: Arc<SessionCore>,
    history: Vec<Message>,
    kind: TerminalKind,
    events: &mpsc::Sender<RunEvent>,
) -> Result<RunOutcome, Error> {
    let revision = core.commit(history)?;
    match kind {
        TerminalKind::Cancelled => {
            core.set_state(SessionState::Cancelling);
            send_terminal(events, RunEvent::Cancelled { revision }).await;
            Err(Error::Cancelled)
        }
        TerminalKind::Failed(error) => {
            core.set_state(SessionState::Failed);
            emit_failure(events, &error, revision).await;
            Err(error)
        }
    }
}

pub(super) async fn send_terminal(events: &mpsc::Sender<RunEvent>, event: RunEvent) {
    let _ = events.send(event).await;
}

async fn emit_failure(events: &mpsc::Sender<RunEvent>, error: &Error, revision: crate::Revision) {
    let diagnostic = match error {
        Error::Provider(error) => error.diagnostic(),
        _ => None,
    };
    if let Some(detail) = diagnostic {
        send_terminal(
            events,
            RunEvent::ProviderDiagnostic {
                detail: crate::ProviderDiagnostic::new(detail),
            },
        )
        .await;
    }
    send_terminal(
        events,
        RunEvent::Failed {
            message: error.to_string(),
            retryability: if error.is_retryable() {
                Retryability::Retryable
            } else {
                Retryability::Permanent
            },
            revision,
        },
    )
    .await;
}
