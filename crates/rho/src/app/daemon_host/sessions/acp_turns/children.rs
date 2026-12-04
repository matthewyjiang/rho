//! The children a session's agent starts on its own, as Claude Code starts
//! a subagent with its Task tool, recorded as child jobs of the session's
//! job (`rho_protocol::ChildRole::Runtime`).
//!
//! Each child's run is reserved beside the session's subagents, so it is
//! listed, attached to and deleted as theirs are, and clients follow its
//! session's events as a subagent's. Rho did not start the child and its
//! conversation is the agent's, so nobody prompts, cancels or resumes it:
//! its session is not saved and shows only while it runs; its status and
//! attach journal stay.

use std::{path::PathBuf, sync::Arc};

use rho_sdk::SessionId;
use tokio::sync::{mpsc, watch};

use super::AcpTurns;
use crate::{
    acp_runtime::runtime_children::{ChildRecord, RuntimeChild, RuntimeChildren, StartedChild},
    app::{
        agent_concurrency::QueueWatch,
        session_runtime::SessionRole,
        subagent_pool::{ChildObserver, ExternalRun, RunSession, RunStarter, StartedSubagent},
    },
    permission::PermissionMode,
    run_artifacts::RunArtifactIdentity,
    session::SessionPersistence,
    subagent::{self, RunPlacement, RESULT_FILE_NAME},
};

/// What records the children the agent of `turns`'s session starts on its
/// own in a turn in permission mode `mode`, as the session's subagents are;
/// `None` where nothing hears of them. Built per turn: a turn runs in the
/// mode and as the agent the session has as it starts.
pub(super) fn for_turn(turns: &AcpTurns, mode: PermissionMode) -> Option<Arc<dyn RuntimeChildren>> {
    Some(Arc::new(SessionChildren {
        observer: turns.children.clone()?,
        placement: RunPlacement::for_parent_session(
            turns.id.to_string(),
            turns.file.subagents_dir(),
        ),
        session: turns.id.clone(),
        workspace: turns.workspace.clone(),
        identity: turns.agent.agent().artifact_identity(),
        mode,
    }))
}

/// Records the children the agent of one turn of a session starts.
struct SessionChildren {
    /// Hears of each child, as of the session's subagents.
    observer: Arc<dyn ChildObserver>,
    /// The folder the session's subagents' runs go in.
    placement: RunPlacement,
    session: SessionId,
    workspace: PathBuf,
    /// What the session's agent runs as, and in which permission mode: a
    /// child runs as its parent does.
    identity: RunArtifactIdentity,
    mode: PermissionMode,
}

impl RuntimeChildren for SessionChildren {
    fn started(&self, child: RuntimeChild) -> StartedChild<'_> {
        Box::pin(async move {
            let placement = self.placement.clone();
            let workspace = self.workspace.clone();
            let (run, directory) = tokio::task::spawn_blocking(move || {
                subagent::reserve_run_directory(&placement, &workspace)
            })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| format!("{error:#}"))?;
            Ok(self.record(child, run, directory))
        })
    }
}

impl SessionChildren {
    /// Child `child`'s run `run`, reserved in `directory`, as its job
    /// follows it.
    fn record(&self, child: RuntimeChild, run: String, directory: PathBuf) -> ChildRecord {
        let RuntimeChild {
            title,
            description,
            task,
            ..
        } = child;
        let output_file = directory.join(RESULT_FILE_NAME);
        let shown_as = SessionId::new();
        let (events, followed) = mpsc::unbounded_channel();
        let prompt = task.text_content();
        let role = SessionRole::Subagent {
            parent: self.session.clone(),
            parent_workspace: Some(self.workspace.clone()),
        };
        let observer = ExternalRun {
            events,
            session: shown_as.clone(),
            cwd: self.workspace.clone(),
            provenance: role.provenance(),
            run: run.clone(),
            status: output_file.clone(),
            prompt: prompt.clone(),
            persistence: SessionPersistence::Ephemeral,
        }
        .observer(&self.identity, self.mode);
        let works_for = Some(self.session.to_string());
        let mut status = self.identity.starting_status();
        status.parent_session_id.clone_from(&works_for);
        let (status_tx, status_rx) = watch::channel(status);
        // Until the run is titled, it shows as what the agent calls it.
        let shown = title
            .or(description)
            .or_else(|| crate::title::placeholder(&prompt));
        self.observer.subagent_started(StartedSubagent {
            run_id: run,
            session: Some(RunSession::External(shown_as)),
            workspace: self.workspace.clone(),
            status: status_rx,
            queue: QueueWatch::default(),
            events: Some(followed),
            task: shown,
            started_by: RunStarter::Runtime,
        });
        ChildRecord {
            output_file,
            works_for,
            identity: self.identity.clone(),
            status_tx: Some(status_tx),
            observer: Some(observer),
        }
    }
}
