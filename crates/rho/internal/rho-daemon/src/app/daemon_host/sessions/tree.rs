//! A session's conversation tree (`rho/session/tree`) and what
//! rewinding one of its workspace checkpoints would do
//! (`rho/session/rewind/preview`), so a client can offer
//! [`rho_protocol::SessionChange::SelectNode`] and
//! [`rho_protocol::SESSION_REWIND`] without reading the
//! session's files. Both change nothing. The preview reads a loaded session
//! between its turns. The tree is answered during a turn too, and for a
//! session the daemon has not loaded, from its file, which loads nothing;
//! either without its checkpoints, so that no client offers a rewind then.

use std::io;

#[path = "tree_page.rs"]
mod page;

use rho_protocol::{
    self as wire, ErrorCode, RpcError, SessionCapability, SessionRewindPreviewParams,
    SessionRewindPreviewResponse, SessionTreeParams, SessionTreeResponse, TreeNodeId,
};
use rho_sdk::SessionId;

use super::{
    capabilities,
    inspect::not_loaded,
    keyed_locks::KeyedLocks,
    open_failed::open_failed,
    reopen::{not_found, parse_session, saved_file, unknown_engine},
    LoadedSession, SessionJob, Sessions,
};
use rho_sessions::{
    app::{
        session_events::row_user_message_id,
        session_runtime::{
            rows_in_file, ListCheckpoints, RewindError, RewindPreview, RewoundConversation,
            TreeRow, WorkspaceRewind,
        },
    },
    session::{
        settled_turn::TurnEnd,
        tree::{NodeId, RowPrompt, SessionTreeItemContent, TreePrompts},
        workspace_checkpoint::{
            AuditResult, CheckpointFileBudgetExceeded, RestoreClassification, RestorePlanEntry,
            UntrackedEffect, UntrackedEffectKind, WorkspaceCheckpointSummary,
        },
        KeptByAgent,
    },
};

// Sizing receipt: prompts saved on one machine ran p50 2,186 and p99 16,018
// characters, and its largest tree 879 rows: whole prompts would make its
// tree ~7 MB of the protocol's 16 MiB line. 200 characters, a row's worth
// in a picker, keep it near 0.3 MB.
/// How much of a prompt a tree row carries.
const PROMPT_CHARS: usize = 200;

/// One lock per session whose tree is read from its file, so that many
/// requests for a large one hold it in memory once, not once each.
pub(super) type FileReads = KeyedLocks<SessionId>;

impl Sessions {
    pub(in crate::app::daemon_host) async fn tree(
        &self,
        params: SessionTreeParams,
    ) -> Result<SessionTreeResponse, RpcError> {
        self.refuse_when_stopping()?;
        let id = parse_session(&params.session)?;
        let prompts = match params.full_text {
            Some(_) => TreePrompts::Full,
            None => TreePrompts::Summary(PROMPT_CHARS),
        };
        let loaded = self.loaded().get(&id).cloned();
        let rows = match loaded {
            Some(session) => {
                session.require(SessionCapability::Rewind)?;
                self.loaded_rows(&session, prompts).await?
            }
            None => None,
        };
        let rows = match rows {
            Some(rows) => rows,
            None => self.rows_from_file(&id, prompts).await?,
        };
        let current = rows
            .iter()
            .find(|row| row.item.active)
            .map(|row| node_to_wire(&row.item.id));
        let rows = rows.into_iter().map(row_to_wire);
        if let Some(page) = params.full_text {
            // Counting JSON escapes across a whole page can scan megabytes.
            return tokio::task::spawn_blocking(move || {
                page::read(rows, current, page.cursor, super::ANSWER_LIMIT)
            })
            .await
            .map_err(|error| RpcError::new(ErrorCode::InternalError, error.to_string()))?;
        }
        Ok(SessionTreeResponse::new(rows.collect(), current))
    }

    /// The rows of loaded `session`'s tree, or `None` once it closed, as
    /// when it was unloaded meanwhile.
    async fn loaded_rows(
        &self,
        session: &LoadedSession,
        prompts: TreePrompts,
    ) -> Result<Option<Vec<TreeRow>>, RpcError> {
        // A turn of its own, or another job writing it.
        let written = || matches!(self.jobs.session_job(&session.id), SessionJob::Busy(_));
        let checkpoints = if written() {
            ListCheckpoints::No
        } else {
            ListCheckpoints::Yes
        };
        // Beside the engine, which a turn holds to its end. Nor does it wait
        // for a change being applied: the tree is then as it was before or
        // after the change, and a client reads it again once one is done.
        let tree = session.handle.saved_tree().clone();
        let mut rows = tokio::task::spawn_blocking(move || tree.rows(checkpoints, prompts))
            .await
            .map_err(anyhow::Error::from)
            .flatten()
            .map_err(|error| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("could not read the session's tree: {error:#}"),
                )
            })?;
        // A turn that started meanwhile: its prompt may be in the rows, and
        // a client that hears of it must not rewind from them.
        if written() {
            for row in rows.iter_mut().flatten() {
                row.checkpoints.clear();
            }
        }
        Ok(rows)
    }

    /// The rows of the tree session `id`, which the daemon has not loaded,
    /// has in its file, none with checkpoints. It waits only for another
    /// such read of the session, not for a load, an unload or a run that has
    /// it, and holds none of those up: one that loads it meanwhile changes
    /// nothing in the answer. An agent runtime's session is refused as a
    /// loaded one is, and as a reopen refuses it when this rho does not know
    /// the runtime.
    async fn rows_from_file(
        &self,
        id: &SessionId,
        prompts: TreePrompts,
    ) -> Result<Vec<TreeRow>, RpcError> {
        let _only_read = self.tree_reads.lock(id).await;
        let file = saved_file(&self.rho_home, id).await?;
        let home = self.rho_home.clone();
        let read = tokio::task::spawn_blocking(move || rows_in_file(&home, &file, prompts)).await;
        read.map_err(anyhow::Error::from)
            .flatten()
            .map_err(|error| match error.downcast_ref::<io::Error>() {
                // Deleted since the index named it.
                Some(gone) if gone.kind() == io::ErrorKind::NotFound => not_found(id),
                _ => open_failed(error),
            })?
            .map_err(|KeptByAgent(runtime)| match runtime {
                Some(runtime) => capabilities::rho_only(runtime, SessionCapability::Rewind),
                None => unknown_engine(id),
            })
    }

    pub(in crate::app::daemon_host) async fn rewind_preview(
        &self,
        params: SessionRewindPreviewParams,
    ) -> Result<SessionRewindPreviewResponse, RpcError> {
        let target = node_from_wire(&params.checkpoint)?;
        let session = self
            .between_turns(&params.session, SessionCapability::Rewind)
            .await?;
        let runtime = session.engine.lock().await;
        let runtime = runtime
            .as_ref()
            .ok_or_else(not_loaded)?
            .rho_for(SessionCapability::Rewind)?;
        let RewindPreview {
            tip,
            turns,
            plan,
            returns_to,
        } = runtime
            .preview_rewind(&target)
            .await
            .map_err(|error| rewind_error(error, "plan the workspace rewind"))?;
        Ok(SessionRewindPreviewResponse::new(
            turns.iter().map(node_to_wire).collect(),
            node_to_wire(&tip),
            u32::try_from(plan.uncaptured_turns).unwrap_or(u32::MAX),
            plan.entries.into_iter().map(file_to_wire).collect(),
            plan.limitations.iter().map(untracked_to_wire).collect(),
            match returns_to {
                Some(row) => wire::RewindConversation::Moves {
                    to: node_to_wire(&row),
                },
                None => wire::RewindConversation::Stays,
            },
        ))
    }
}

/// The wire error for a rewind, or its preview, that changed nothing:
/// `doing` names what failed, as "rewind the workspace".
pub(super) fn rewind_error(error: RewindError, doing: &str) -> RpcError {
    match error {
        RewindError::Refused(error) => {
            RpcError::new(ErrorCode::InvalidParams, format!("{error:#}"))
        }
        RewindError::Failed(error) => RpcError::new(
            ErrorCode::InternalError,
            format!("could not {doing}: {error:#}"),
        ),
        moved @ RewindError::Moved { .. } => {
            RpcError::new(ErrorCode::ConversationMoved, moved.to_string())
        }
    }
}

/// What a rewind did, as `rho/session/rewind` answers it.
pub(super) fn rewind_to_wire(rewind: WorkspaceRewind) -> wire::SessionRewindResponse {
    let WorkspaceRewind {
        turns,
        audit,
        conversation,
    } = rewind;
    let files = audit
        .entries
        .into_iter()
        .map(|entry| {
            let result = match entry.result() {
                AuditResult::Written => wire::RewoundFileResult::Written,
                AuditResult::Left => wire::RewoundFileResult::Left,
                AuditResult::Failed(error) => wire::RewoundFileResult::Failed {
                    error: error.to_owned(),
                },
            };
            wire::RewoundFile::new(entry.path, action_to_wire(entry.classification), result)
        })
        .collect();
    let conversation = match conversation {
        RewoundConversation::Moved { row } => wire::RewoundConversation::Moved {
            to: node_to_wire(&row),
        },
        RewoundConversation::Stayed => wire::RewoundConversation::Stayed,
        RewoundConversation::MoveFailed(error) => wire::RewoundConversation::MoveFailed {
            error: error.to_string(),
        },
    };
    wire::SessionRewindResponse::new(
        turns.iter().map(node_to_wire).collect(),
        files,
        audit.limitations.iter().map(untracked_to_wire).collect(),
        u32::try_from(audit.uncaptured_turns).unwrap_or(u32::MAX),
        conversation,
    )
}

/// The node a client names, or `InvalidParams` for an id no node can have.
pub(super) fn node_from_wire(id: &TreeNodeId) -> Result<NodeId, RpcError> {
    NodeId::from_string(id.as_str())
        .map_err(|error| RpcError::new(ErrorCode::InvalidParams, format!("{error:#}")))
}

fn node_to_wire(node: &NodeId) -> TreeNodeId {
    TreeNodeId::new(node.as_str())
}

fn row_to_wire(TreeRow { item, checkpoints }: TreeRow) -> wire::SessionTreeRow {
    let content = match item.content {
        SessionTreeItemContent::SessionStart => wire::TreeRowContent::SessionStart,
        SessionTreeItemContent::Turn { prompt, end } => wire::TreeRowContent::Turn(
            wire::TreeTurn::new(prompt.map(prompt_to_wire), end.map(turn_end_to_wire)),
        ),
        SessionTreeItemContent::Compaction(facts) => match &facts.handoff {
            Some(handoff) => wire::TreeRowContent::Handoff {
                counts: facts.counts(),
                handoff: handoff.clone(),
            },
            None => wire::TreeRowContent::Compaction(facts.counts()),
        },
    };
    wire::SessionTreeRow::new(
        node_to_wire(&item.id),
        item.parent.as_ref().map(node_to_wire),
        item.saved_at,
        content,
        checkpoints.iter().map(checkpoint_to_wire).collect(),
    )
}

fn prompt_to_wire(prompt: RowPrompt) -> wire::TreePrompt {
    wire::TreePrompt::new(
        row_user_message_id(&prompt.origin, prompt.key.as_ref()),
        prompt.text.unwrap_or_default(),
    )
    .with_source(prompt.source)
}

fn turn_end_to_wire(end: TurnEnd) -> wire::TreeTurnEnd {
    match end {
        TurnEnd::Completed | TurnEnd::Refused | TurnEnd::TokenLimit | TurnEnd::StepLimit => {
            wire::TreeTurnEnd::Completed
        }
        TurnEnd::Cancelled | TurnEnd::TimedOut => wire::TreeTurnEnd::Cancelled,
        TurnEnd::Failed | TurnEnd::ReasoningDeadline => wire::TreeTurnEnd::Failed,
        TurnEnd::Unknown => wire::TreeTurnEnd::Unknown,
    }
}

fn checkpoint_to_wire(checkpoint: &WorkspaceCheckpointSummary) -> wire::TurnCheckpoint {
    wire::TurnCheckpoint::new(
        node_to_wire(&checkpoint.node_id),
        u32::try_from(checkpoint.file_count).unwrap_or(u32::MAX),
        checkpoint
            .limitations
            .iter()
            .map(untracked_to_wire)
            .collect(),
    )
}

fn untracked_to_wire(effect: &UntrackedEffect) -> wire::UntrackedEffect {
    let kind = match effect.kind {
        UntrackedEffectKind::ShellCommand => wire::UntrackedEffectKind::Shell,
        UntrackedEffectKind::UntrackedMutatingTool | UntrackedEffectKind::ExternalEffect => {
            wire::UntrackedEffectKind::Tool
        }
    };
    wire::UntrackedEffect::new(kind, effect.source.clone())
}

fn file_to_wire(entry: RestorePlanEntry) -> wire::RewindFile {
    wire::RewindFile::new(
        entry.path,
        action_to_wire(entry.classification),
        entry
            .over_budget
            .map(|CheckpointFileBudgetExceeded { asked, limit }| {
                wire::CaptureBudget::new(asked, limit)
            }),
    )
}

fn action_to_wire(classification: RestoreClassification) -> wire::RewindAction {
    match classification {
        RestoreClassification::Modify => wire::RewindAction::Restore,
        RestoreClassification::Create => wire::RewindAction::Recreate,
        RestoreClassification::Delete => wire::RewindAction::Delete,
        RestoreClassification::Conflict => wire::RewindAction::Conflict,
        RestoreClassification::Unsupported => wire::RewindAction::Unsupported,
        RestoreClassification::Skipped => wire::RewindAction::Unchanged,
    }
}

#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;
