//! A parent's messages to its runs: to a run's live turn while it runs, or,
//! once a Rho run that saved its session ended and its result reached the
//! parent, to a follow-up of it, a new run under the same id that continues
//! that session with the message as its next turn.

use std::{path::PathBuf, time::Instant};

use super::{AgentEntry, SubagentManager, ValidatedMessage};
use crate::{
    app::{
        agent_executor::{
            AgentLaunchRequest, AgentRunHandle, ChildConversation, DelegatedBinding,
            LaunchWorkspace,
        },
        subagent_pool::{child_events, ChildEventSender, StartedSubagent},
    },
    session::SessionPersistence,
};

/// Where a parent's message to a run goes.
enum Delivery {
    /// To the run's live turn.
    Live(AgentRunHandle),
    /// To a follow-up of the run, which ended, as the next turn of its
    /// session: the follow-up's run, which already started.
    FollowedUp(AgentRunHandle, StartedSubagent),
}

/// What a run launched with, besides its prompt, which a follow-up of the
/// run launches with again.
#[derive(Clone)]
pub(super) struct RunLaunch {
    pub(super) binding: DelegatedBinding,
    pub(super) parent_session_id: rho_sdk::SessionId,
    pub(super) parent_workspace: Option<PathBuf>,
    pub(super) persistence: SessionPersistence,
    pub(super) output_file: PathBuf,
    pub(super) workspace: LaunchWorkspace,
    /// Where the run works: its parent's workspace, or its worktree.
    pub(super) works_in: PathBuf,
}

impl RunLaunch {
    /// The request that launches run `run_id` with `prompt`, holding
    /// `conversation`.
    pub(super) fn request(
        self,
        run_id: &str,
        prompt: &str,
        events: Option<ChildEventSender>,
        conversation: ChildConversation,
    ) -> AgentLaunchRequest {
        AgentLaunchRequest {
            binding: self.binding,
            prompt: prompt.to_owned(),
            run_id: run_id.to_owned(),
            parent_session_id: self.parent_session_id,
            parent_workspace: self.parent_workspace,
            persistence: self.persistence,
            output_file: self.output_file,
            events,
            workspace: self.workspace,
            conversation,
        }
    }
}

impl SubagentManager {
    /// Sends `message` to run `id`: to its live turn while it runs, or, once
    /// it ended, as a follow-up of it (see [`Self::follow_up`]).
    pub(crate) async fn message(&self, id: &str, message: &ValidatedMessage) -> anyhow::Result<()> {
        let id = crate::subagent::normalize_id(id)?;
        // Decided under the registry lock, which no await may hold.
        let delivery = {
            let mut entries = self.inner.lock().expect("delegated registry lock");
            let entry = entries
                .get_mut(&id)
                .ok_or_else(|| anyhow::anyhow!("unknown delegated run '{id}'"))?;
            match entry.handle.is_complete() {
                false => Delivery::Live(entry.handle.clone()),
                true => {
                    let (handle, started) = self.follow_up(&id, entry, message)?;
                    Delivery::FollowedUp(handle, started)
                }
            }
        };
        match delivery {
            Delivery::Live(handle) => handle.message_from_parent(message).await,
            Delivery::FollowedUp(handle, started) => {
                if let Some(observer) = &self.observer {
                    observer.subagent_started(started);
                }
                self.registered(handle);
                Ok(())
            }
        }
    }

    /// Follows up `entry`, run `id`, which ended: launches it again in its
    /// own session, under the same id and with the same agent, workspace,
    /// and title, with `message` as the session's next turn, and makes the
    /// new run the entry's, whose result is delivered when it ends. Refused
    /// while the run's result has not reached the parent, which the new run
    /// would replace, and for a run whose session cannot be continued: one
    /// on another runtime, or one its parent did not save. Called under the
    /// registry lock, so two follow-ups of a run never both launch.
    fn follow_up(
        &self,
        id: &str,
        entry: &mut AgentEntry,
        message: &ValidatedMessage,
    ) -> anyhow::Result<(AgentRunHandle, StartedSubagent)> {
        let cannot = |why: &str| anyhow::anyhow!("delegated run '{id}' has finished, {why}");
        anyhow::ensure!(
            entry.observed,
            cannot("and its result has not reached you yet: read it with action=status, then follow up")
        );
        let session = entry.handle.session().cloned().ok_or_else(|| {
            cannot(
                "and only a Rho-runtime run's session can be followed up; start a new run instead",
            )
        })?;
        let launch = entry
            .launch
            .clone()
            .ok_or_else(|| cannot("and was never launched"))?;
        anyhow::ensure!(
            launch.persistence == SessionPersistence::Saved,
            cannot("and its session was not saved, so it cannot be followed up; start a new run instead")
        );
        anyhow::ensure!(
            launch.works_in.is_dir(),
            cannot(&format!(
                "and the directory it worked in, {}, is gone",
                launch.works_in.display()
            ))
        );
        let works_in = launch.works_in.clone();
        let conversation = ChildConversation::FollowUp {
            session,
            title: entry.handle.status().title,
        };
        let (events, followed) = child_events(self.observer.as_ref());
        let request = launch.request(id, message.as_str(), events, conversation);
        let handle = self.executor.spawn(request)?;
        entry.handle = handle.clone();
        entry.started = Instant::now();
        entry.observed = false;
        entry.explicitly_observed = false;
        let started = StartedSubagent::of(id.to_owned(), works_in, &handle, followed);
        Ok((handle, started))
    }
}
