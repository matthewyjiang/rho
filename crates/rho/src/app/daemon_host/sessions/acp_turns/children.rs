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

use crate::{
    acp_runtime::runtime_children::{ChildRecord, RuntimeChild, RuntimeChildren, StartedChild},
    app::{
        agent_concurrency::QueueWatch,
        subagent_pool::{ChildObserver, ExternalRun, RunSession, StartedBy, StartedSubagent},
    },
    cli_runtime::{CliPrompt, PromptBlock},
    permission::PermissionMode,
    run_artifacts::RunArtifactIdentity,
    session::{SessionOrigin, SessionPersistence, SessionProvenance, SessionTarget},
    subagent::{self, RunPlacement, RESULT_FILE_NAME},
};

/// Records the children the agent of one turn of a session starts.
pub(super) struct SessionChildren {
    /// Hears of each child, as of the session's subagents.
    pub(super) observer: Arc<dyn ChildObserver>,
    /// The session, and the folder its subagents' runs go in.
    pub(super) placement: RunPlacement,
    pub(super) session: SessionId,
    pub(super) workspace: PathBuf,
    /// What the session's agent runs as, and in which permission mode: a
    /// child runs as its parent does.
    pub(super) identity: RunArtifactIdentity,
    pub(super) mode: PermissionMode,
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
        let prompt = prompt_text(&task);
        let observer = ExternalRun {
            events,
            session: shown_as.clone(),
            cwd: self.workspace.clone(),
            provenance: SessionProvenance {
                origin: SessionOrigin::Subagent,
                parent: Some(SessionTarget::new(
                    self.session.to_string(),
                    self.workspace.clone(),
                )),
                started_by: None,
            },
            run: run.clone(),
            status: output_file.clone(),
            prompt: prompt.clone(),
            persistence: SessionPersistence::Ephemeral,
        }
        .observer(&self.identity, self.mode);
        let mut status = self.identity.starting_status();
        status.parent_session_id = self.placement.parent_session_id().map(str::to_owned);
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
            started_by: StartedBy::Runtime,
        });
        ChildRecord {
            output_file,
            identity: self.identity.clone(),
            status_tx: Some(status_tx),
            observer: Some(observer),
        }
    }
}

/// The text of a child's task, as its session records its prompt.
fn prompt_text(task: &CliPrompt) -> String {
    task.blocks()
        .iter()
        .filter_map(|block| match block {
            PromptBlock::Text { text } => Some(text.as_str()),
            PromptBlock::Image { .. } => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}
