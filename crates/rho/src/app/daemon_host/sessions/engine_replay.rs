//! Reading a saved session another engine than Rho's own loop ran
//! ([`SessionEngine`]): a subagent run on an external agent runtime, whose
//! file holds only its prompt and reply. Its replay is what the run showed,
//! from the run's attach journal, mapped as the run's live stream mapped it
//! ([`ExternalEvents`]), so a client sees the run the same whether it
//! followed it live or observes it later, after a restart included.

use std::path::{Path, PathBuf};

use rho_protocol::{
    self as wire, Cursor, DetachReason, ErrorCode, RpcError, SessionAttachResponse, Subscription,
};
use rho_sdk::SessionId;

use super::{attach_response, feed::Feed, store::store_blocking};
use crate::{
    app::{
        daemon_host::{
            jobs::{JobRecord, JobState, TurnEnd},
            subagents::{outcome, run_end},
        },
        session_events::{external_options, ExternalEvents},
    },
    run_artifacts::{AttachmentEvent, AttachmentReader},
    session::{Session as StoredSession, SessionEngine},
    subagent::{self, RunStatus, ATTACHMENT_FILE_NAME, RESULT_FILE_NAME},
};

/// What runs the turns of session `id`, saved in `workspace`: `None` for
/// Rho's own loop.
pub(super) async fn saved_engine(
    workspace: PathBuf,
    id: &SessionId,
) -> Result<Option<SessionEngine>, RpcError> {
    let id = id.clone();
    store_blocking("read the session's engine", move || {
        StoredSession::engine_by_id(&workspace, id.as_str())
    })
    .await
}

/// The replay of session `id`, saved in `workspace`, which `engine` ran, as
/// a client resuming from `after` gets it, then nothing. `last` is the
/// session's last job, if the daemon still knows it.
pub(super) async fn read(
    id: &SessionId,
    workspace: &Path,
    engine: SessionEngine,
    after: Option<&Cursor>,
    last: Option<&JobRecord>,
) -> Result<(SessionAttachResponse, Subscription), RpcError> {
    let SessionEngine::Acp {
        run,
        permission_mode,
        ..
    } = engine
    else {
        return Err(RpcError::new(
            ErrorCode::SessionOpenFailed,
            format!("session {id} ran on an engine this daemon does not know"),
        ));
    };
    let (status, events) = store_blocking("read the run's events", move || read_run(&run)).await?;
    let ended = last.and_then(|job| match &job.state {
        JobState::Ended(end) => Some(end.clone()),
        JobState::Idle | JobState::Queued | JobState::Running | JobState::WaitingForInput => None,
    });
    let feed = replay(&status, &events, permission_mode, ended);
    feed.close(DetachReason::NotLoaded);
    Ok(attach_response(workspace, feed.attach(after)))
}

/// Run `run`'s status and the events its attach journal recorded.
fn read_run(run: &str) -> anyhow::Result<(RunStatus, Vec<AttachmentEvent>)> {
    let directory = subagent::resolve_run_directory(run)?;
    let status = subagent::read_status(&directory.join(RESULT_FILE_NAME))
        .ok_or_else(|| anyhow::anyhow!("run {run} has no status that reads"))?;
    let events = AttachmentReader::new(directory.join(ATTACHMENT_FILE_NAME)).read_new()?;
    Ok((status, events))
}

/// The stream of a run whose `status` and recorded `events` the run left,
/// in permission mode `mode`, as its live stream showed it: one turn, the
/// run, which ended as `ended` says, or as its status does when the daemon
/// no longer knows its job. A run whose status never ended was cut short
/// by a daemon that stopped.
fn replay(
    status: &RunStatus,
    events: &[AttachmentEvent],
    mode: wire::PermissionMode,
    ended: Option<TurnEnd>,
) -> Feed {
    let options = external_options(
        status.provider.as_deref().unwrap_or_default(),
        status.model.as_deref(),
        mode,
    );
    let turn = wire::TurnId::new(uuid::Uuid::new_v4().hyphenated().to_string());
    let feed = Feed::new(
        wire::JobState::Running,
        Some(turn.clone()),
        status.title.clone(),
        options,
        status.agent_id.clone().unwrap_or_default(),
    );
    let mut mapped = ExternalEvents::default();
    feed.publish(events.iter().flat_map(|event| mapped.map(event)));
    let end = ended
        .or_else(|| run_end(status, /*stopping*/ false))
        .unwrap_or(TurnEnd::Interrupted);
    let ended_turn = outcome(&end, status).map(|outcome| wire::SessionEvent::TurnEnded {
        turn: turn.clone(),
        outcome,
    });
    let state = wire::SessionEvent::State {
        state: (&JobState::Ended(end)).into(),
        turn: Some(turn),
    };
    feed.publish(ended_turn.into_iter().chain([state]));
    // Nothing of it runs or wakes it: it is settled.
    feed.update_activity(|| false);
    feed
}

#[cfg(test)]
#[path = "engine_replay_tests.rs"]
mod tests;
