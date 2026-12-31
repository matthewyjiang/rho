//! Reading a saved session another engine than Rho's own loop ran
//! ([`SessionEngine`]): a subagent or workflow agent node run on an
//! external agent runtime, whose file holds its prompt and reply, or a
//! daemon session such an agent runs turn by turn, whose file holds every
//! prompt and reply. Its replay is what the agent showed, from the attach
//! journal, mapped as the live stream mapped it ([`ExternalEvents`]), so a
//! client sees it the same whether it followed it live or observes it
//! later, after a restart included. A daemon session a handoff moved from
//! Rho's loop to such an agent shows what it showed before the handoff
//! first, from its file.

use std::path::{Path, PathBuf};

use rho_protocol::{
    self as wire, Cursor, DetachReason, RpcError, SessionAttachAnswer, Subscription,
};
use rho_sdk::SessionId;

use super::{
    acp_turns::{self, handed_off},
    attach_response,
    child_feeds::turn_end,
    feed::Feed,
    last_turn,
    reopen::unknown_engine,
    store::{store_blocking, store_failed},
};
use crate::app::daemon_host::{
    jobs::{JobRecord, JobState, TurnEnd},
    subagents::{outcome, run_end},
};
use rho_other_agents::{
    run_artifacts::{AttachmentEvent, AttachmentReader},
    subagent::{self, RunStatus, ATTACHMENT_FILE_NAME, RESULT_FILE_NAME},
};
use rho_sessions::{
    app::session_events::{external_options, past_turn_end, ExternalEvents},
    session::{
        settled_turn::SettledTurn, tree::ProjectedMessage, HandedOff, Session as StoredSession,
        SessionEngine, TurnEngine,
    },
};

/// What runs the turns of session `id`, saved in `workspace`, and how a
/// handoff to an agent left it, read at once from its file.
pub(super) async fn saved_engine(
    workspace: PathBuf,
    id: &SessionId,
) -> Result<TurnEngine, RpcError> {
    let id = id.clone();
    store_blocking("read the session's engine", move || {
        StoredSession::turn_engine_by_id(&workspace, id.as_str())
    })
    .await
}

/// The replay of session `id`, saved in `workspace`, which `engine` ran, as
/// a client resuming from `after` gets it, then nothing. `handed_off` says
/// how a handoff to that engine left it, if one did; `last_job` is the job
/// of the run that wrote it, if the daemon still knows it.
pub(super) async fn read(
    sessions: &super::Sessions,
    id: &SessionId,
    workspace: &Path,
    engine: SessionEngine,
    handed_off: Option<HandedOff>,
    after: Option<&Cursor>,
    last_job: Option<&JobRecord>,
) -> Result<(SessionAttachAnswer, Subscription), RpcError> {
    let feed = match engine {
        SessionEngine::Acp {
            artifacts,
            permission_mode,
        } => {
            let (status, events) = store_blocking("read the run's events", move || {
                let directory = artifacts.directory(&rho_other_agents::paths::rho_dir()?);
                let status = subagent::read_status(&directory.join(RESULT_FILE_NAME))
                    .ok_or_else(|| no_status(&directory))?;
                Ok((status, read_journal(&directory)?))
            })
            .await?;
            replay(
                &status,
                &events,
                &[],
                workspace,
                permission_mode,
                /*added_dirs*/ Vec::new(),
                last_job,
            )
        }
        SessionEngine::AcpSession {
            artifacts,
            permission_mode,
        }
        | SessionEngine::AgentSession {
            artifacts,
            permission_mode,
            ..
        } => {
            let (cwd, session) = (workspace.to_path_buf(), id.clone());
            let (folder, directory, run) = store_blocking("read the session's agent", move || {
                let directory = artifacts.directory(&rho_other_agents::paths::rho_dir()?);
                let folder = SessionFolder::read(&directory, &cwd, &session, permission_mode);
                let run = subagent::read_status(&directory.join(RESULT_FILE_NAME))
                    .map(|status| anyhow::Ok((status, read_journal(&directory)?)))
                    .transpose()?;
                Ok((folder, directory, run))
            })
            .await?;
            match (run, &handed_off) {
                // Its title is the session's, which its agent's runs leave
                // to the session.
                (Some((status, events)), handed_off) => {
                    let status = RunStatus {
                        title: folder.title.or(status.title),
                        ..status
                    };
                    let earlier = handed_off
                        .as_ref()
                        .map_or(&[][..], |handed_off| &handed_off.earlier[..]);
                    replay(
                        &status,
                        &events,
                        earlier,
                        workspace,
                        folder.mode,
                        folder.added_dirs,
                        last_job,
                    )
                }
                // A session a handoff moved to an agent has no run until the
                // agent's first turn.
                (None, Some(handed_off)) => before_first_turn(
                    &handed_off.earlier,
                    folder.title,
                    handed_off.agent.as_str(),
                    workspace,
                    folder.mode,
                    folder.added_dirs,
                ),
                (None, None) => {
                    return Err(store_failed(
                        "read the session's agent",
                        &no_status(&directory),
                    ))
                }
            }
        }
        SessionEngine::Unknown => {
            return Err(unknown_engine(id));
        }
    };
    sessions.seed_unopened(id, workspace, &feed).await?;
    feed.close(DetachReason::NotLoaded);
    Ok(attach_response(
        workspace,
        feed.attach(super::ResumeFrom::cursor(after)),
        /*missing*/ Vec::new(),
    ))
}

/// The events the attach journal among a run's artifacts in `directory`
/// recorded.
fn read_journal(directory: &Path) -> anyhow::Result<Vec<AttachmentEvent>> {
    AttachmentReader::new(directory.join(ATTACHMENT_FILE_NAME)).read_new()
}

/// Why a run whose artifacts are in `directory` does not replay.
fn no_status(directory: &Path) -> anyhow::Error {
    anyhow::anyhow!(
        "the run in {} has no status that reads",
        directory.display()
    )
}

/// What a daemon session an agent runs keeps besides its run, which a
/// client sees as it would once the session loads, read as the loaded
/// session reads it: what does not read fails closed for the sessions it
/// starts, and leaves the title out.
struct SessionFolder {
    /// The permission mode it runs in.
    mode: wire::PermissionMode,
    /// The directories it added beside its workspace.
    added_dirs: Vec<PathBuf>,
    title: Option<String>,
}

impl SessionFolder {
    /// What the folder `directory` of session `id`, saved in `cwd`'s
    /// workspace and created in mode `created_in`, keeps.
    fn read(
        directory: &Path,
        cwd: &Path,
        id: &SessionId,
        created_in: wire::PermissionMode,
    ) -> Self {
        Self {
            mode: acp_turns::settings::kept_permission_mode(directory).unwrap_or(created_in),
            added_dirs: StoredSession::session_metadata_by_id(
                cwd,
                id.as_str(),
                rho_sessions::added_dirs::METADATA_KEY,
            )
            .map(|encoded| {
                let mut dirs = rho_sessions::added_dirs::saved_dirs(encoded.as_deref());
                dirs.retain(|dir| dir.is_dir());
                dirs
            })
            .unwrap_or_else(|error| {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::engine_replay", %error, "could not read the session's added directories");
                Vec::new()
            }),
            title: StoredSession::title(cwd, id.as_str()).unwrap_or_else(|error| {
                tracing::debug!(target: "rho_coding_agent::app::daemon_host::sessions::engine_replay", %error, "could not read the session's title");
                None
            }),
        }
    }
}

/// The stream of a run whose `status` and recorded `events` the run left,
/// in permission mode `mode` with `added_dirs`, as its live stream showed
/// it, framed as one turn, which ended as `job` says, or as its status
/// does when the daemon no longer knows its job. A daemon session's journal
/// holds every turn, each from its prompt, so its replay shows them all,
/// under that one turn's id, ending as its last turn did. A run whose status
/// never ended was cut short by a daemon that stopped.
fn replay(
    status: &RunStatus,
    events: &[AttachmentEvent],
    earlier: &[ProjectedMessage],
    workspace: &Path,
    mode: wire::PermissionMode,
    added_dirs: Vec<PathBuf>,
    job: Option<&JobRecord>,
) -> Feed {
    let mut options = external_options(
        status.provider.as_deref().unwrap_or_default(),
        status.model.as_deref(),
        mode,
    );
    options.added_dirs = added_dirs;
    let turn = wire::TurnId::new(uuid::Uuid::new_v4().hyphenated().to_string());
    let feed = Feed::new(
        wire::JobState::Running,
        Some(turn.clone()),
        status.title.clone(),
        options,
        status.agent_id.clone().unwrap_or_default(),
    );
    handed_off::publish_earlier(&feed, earlier, workspace);
    let end = job
        .and_then(|job| job.state.ended())
        .cloned()
        .or_else(|| run_end(status, /*stopping*/ false))
        .unwrap_or(TurnEnd::Interrupted);
    let outcome = outcome(&end, status);
    let settled = if job.is_none_or(last_turn::journaled) {
        last_turn::settled(&end, outcome.as_ref())
    } else {
        // The job and the status are of a turn the journal lacks.
        None
    };
    publish_journal(&feed, events, settled.as_ref());
    feed.publish(turn_end(&turn, outcome, (&JobState::Ended(end)).into()));
    // Nothing of it runs or wakes it: it is settled.
    feed.update_activity(|| false);
    feed
}

/// The stream of a session titled `title` a handoff moved to `agent`, in
/// permission mode `mode` with `added_dirs`, before the agent's first turn:
/// what it showed before the handoff, `earlier`, saved in `workspace`, and
/// settled, with no turn.
fn before_first_turn(
    earlier: &[ProjectedMessage],
    title: Option<String>,
    agent: &str,
    workspace: &Path,
    mode: wire::PermissionMode,
    added_dirs: Vec<PathBuf>,
) -> Feed {
    let mut options = external_options("", /*model*/ None, mode);
    options.added_dirs = added_dirs;
    let feed = Feed::new(
        wire::JobState::Idle,
        /*turn*/ None,
        title,
        options,
        agent.to_owned(),
    );
    handed_off::publish_earlier(&feed, earlier, workspace);
    feed.update_activity(|| false);
    feed
}

/// Publishes to `feed` what a journal's `events` showed, as the live
/// stream mapped them, but for the terminals of the processes served
/// `process` starts ran ([`without_terminals`]). A journal a dying daemon
/// cut off leaves its calls running, which this closes. `settled` says how
/// the last turn ended, which the journal does not keep.
pub(super) fn publish_journal(
    feed: &Feed,
    events: &[AttachmentEvent],
    settled: Option<&SettledTurn>,
) {
    let mut mapped = ExternalEvents::default();
    feed.publish(
        events
            .iter()
            .flat_map(|event| mapped.map(event))
            .map(without_terminals)
            .map(unsteered),
    );
    feed.publish(mapped.cut_short());
    if !events.is_empty() {
        feed.publish(settled.and_then(past_turn_end));
    }
}

/// `event` as history: a steer's user message replays as one, carrying no
/// steer id, which marks a steer that just applied.
fn unsteered(mut event: wire::SessionEvent) -> wire::SessionEvent {
    if let wire::SessionEvent::UserMessage { steer, .. } = &mut event {
        *steer = None;
    }
    event
}

/// `event` without the terminals it shows. A journal is read only as the
/// session loads, or while nothing has it loaded, and the processes its
/// served calls started ended with the load that ran them, so none of
/// those terminals has output to send: a Rho session's replay shows a
/// process's terminal only while it runs (`session_events/replay.rs`).
fn without_terminals(mut event: wire::SessionEvent) -> wire::SessionEvent {
    if let wire::SessionEvent::ToolCall(update) = &mut event {
        if let Some(content) = &mut update.content {
            content.retain(|content| !matches!(content, wire::ToolContent::Terminal { .. }));
        }
    }
    event
}

#[cfg(test)]
#[path = "engine_replay_tests.rs"]
mod tests;
