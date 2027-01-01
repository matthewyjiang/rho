//! Moving a session's conversation to another node of its saved tree.
//!
//! The runtime is rebuilt around the node's conversation, as a permission
//! mode change rebuilds it around the live one, and the session file's leaf
//! moves there, so later turns branch from the node and the nodes after it
//! stay in the tree. The session keeps its settings, tools, and added
//! directories: those belong to the session, not to a node. Its model
//! belongs to it too, unless it cannot read the node: the session then
//! continues on the model that wrote what it cannot read, when that model
//! reads all of it and the session can switch to it; else its next turn
//! hands the node's conversation off first (see `handoff.rs`). A node
//! another runtime ran is refused. Clients find the nodes in
//! [`SavedTree::rows`].

use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, OnceLock},
};

use super::{model_scoped_config, open::prompt_cache_key, SessionRuntime, SettingChangeError};
use crate::{
    config::Config,
    prompt::model_prompts::ModelPromptProblem,
    session::{
        read_saved_tree,
        tree::{
            DisplayRowOrigin, MessageKey, NodeId, ProjectedMessage, SessionTreeItem, TreePrompts,
        },
        workspace_checkpoint::WorkspaceCheckpointSummary,
        KeptByAgent, Session as StoredSession, TreeReader,
    },
};

/// A row of the session's tree as `/tree` lists it, with the workspace
/// checkpoints of the turns that started on it.
#[derive(Debug)]
pub struct TreeRow {
    pub item: SessionTreeItem,
    /// Oldest first: the checkpoint of the row's prompt's turn, then of
    /// turns that carried the row on without a prompt, as one delivering
    /// background results does. A turn that compacted part way ended on a
    /// later row, and lists here still. Without the ones too old to
    /// rewind.
    pub checkpoints: Vec<WorkspaceCheckpointSummary>,
}

impl TreeRow {
    fn without_checkpoints(item: SessionTreeItem) -> Self {
        Self {
            item,
            checkpoints: Vec::new(),
        }
    }
}

/// Whether [`SavedTree::rows`] reads the turns' workspace checkpoints, or
/// leaves every row without.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListCheckpoints {
    Yes,
    No,
}

/// A session's saved tree, read beside the runtime, which a running turn
/// holds (see [`TreeReader`]). Empty until the session's first save. Clones
/// read the same session.
#[derive(Clone, Default)]
pub struct SavedTree(Arc<OnceLock<TreeReader>>);

impl SavedTree {
    /// The tree of `stored`, a session already saved.
    pub(super) fn of(stored: &StoredSession) -> Self {
        Self(Arc::new(OnceLock::from(TreeReader::of(stored))))
    }

    /// Reads `stored` from now on, which the session's first save made.
    pub(super) fn saved_as(&self, stored: &StoredSession) {
        self.0.get_or_init(|| TreeReader::of(stored));
    }

    /// The saved prefix of a running turn, ending before a known model reply.
    pub async fn before_reply(
        &self,
        after: Option<DisplayRowOrigin>,
        reply: MessageKey,
    ) -> anyhow::Result<Option<Vec<ProjectedMessage>>> {
        let Some(reader) = self.0.get().cloned() else {
            return Ok(None);
        };
        tokio::task::spawn_blocking(move || reader.before_reply(after.as_ref(), &reply)).await?
    }

    /// The tree, one row for each prompt, each with the workspace
    /// checkpoints of the turns that started on it if `checkpoints` asks;
    /// empty when nothing is saved, and `None` once the session closed.
    pub fn rows(
        &self,
        checkpoints: ListCheckpoints,
        prompts: TreePrompts,
    ) -> anyhow::Result<Option<Vec<TreeRow>>> {
        let Some(reader) = self.0.get() else {
            return Ok(Some(Vec::new()));
        };
        // Before the tree, which then holds every node they name.
        let checkpoints = match checkpoints {
            ListCheckpoints::Yes => reader.checkpoints()?,
            ListCheckpoints::No => Vec::new(),
        };
        reader.with_tree(|tree| {
            let items = tree.turn_items_with(prompts)?;
            // As the loop below leaves them, without holding up a save.
            if checkpoints.is_empty() {
                return Ok(items
                    .into_iter()
                    .map(TreeRow::without_checkpoints)
                    .collect());
            }
            let row_of: HashMap<&NodeId, usize> = items
                .iter()
                .enumerate()
                .flat_map(|(row, item)| item.run.iter().map(move |node| (node, row)))
                .collect();
            let mut taken = vec![Vec::new(); items.len()];
            for checkpoint in checkpoints {
                // One saved before rewind boundaries cannot be rewound.
                let Some(before) = &checkpoint.before_node_id else {
                    continue;
                };
                let row = tree
                    .turn_start(before, &checkpoint.node_id)
                    .and_then(|start| row_of.get(start));
                if let Some(&row) = row {
                    taken[row].push(checkpoint);
                }
            }
            Ok(items
                .into_iter()
                .zip(taken)
                .map(|(item, checkpoints)| TreeRow { item, checkpoints })
                .collect())
        })
    }
}

/// The rows of the tree the session file at `path`, under `rho_home`,
/// holds, whoever has the session open or nobody, each without checkpoints,
/// as only an open session rewinds (see [`read_saved_tree`]).
pub fn rows_in_file(
    rho_home: &Path,
    path: &Path,
    prompts: TreePrompts,
) -> anyhow::Result<Result<Vec<TreeRow>, KeptByAgent>> {
    let tree = match read_saved_tree(rho_home, path)? {
        Ok(tree) => tree,
        Err(kept) => return Ok(Err(kept)),
    };
    let items = tree.turn_items_with(prompts)?.into_iter();
    Ok(Ok(items.map(TreeRow::without_checkpoints).collect()))
}

/// Why [`SessionRuntime::select_node`] left the conversation where it was.
#[derive(Debug, thiserror::Error)]
pub enum SelectNodeError {
    /// Nothing is saved yet, so the session has no tree.
    #[error("the session has no saved conversation yet")]
    Unsaved,
    /// The session's tree holds no such node.
    #[error("the session's tree has no node '{0}'")]
    UnknownNode(NodeId),
    /// Another runtime ran the conversation at the node, which a session on
    /// rho's loop cannot continue yet.
    #[error("{} ran the conversation at that point, and a session cannot move back across a switch of runtime yet", runtime_name(*.0))]
    OtherRuntime(rho_protocol::AgentRuntime),
    #[error(transparent)]
    Change(SettingChangeError),
}

/// A runtime as a refusal names it.
fn runtime_name(runtime: rho_protocol::AgentRuntime) -> &'static str {
    rho_other_agents::agent_runtime::AgentRuntime::try_from(runtime).map_or(
        "another runtime",
        rho_other_agents::agent_runtime::AgentRuntime::display_name,
    )
}

impl SessionRuntime {
    /// The row of the session's tree holding `node`.
    pub(crate) fn tree_row_of(&self, node: &NodeId) -> anyhow::Result<NodeId> {
        let stored = self
            .storage
            .file()
            .ok_or_else(|| anyhow::anyhow!("the session has no saved conversation yet"))?;
        stored.with_session_tree(|tree| {
            tree.turn_items()?
                .into_iter()
                .find(|item| item.run.contains(node))
                .map(|item| item.id)
                .ok_or_else(|| anyhow::anyhow!("no row of the session's tree holds node '{node}'"))
        })
    }

    /// How full the session's context is, between turns.
    pub fn context_estimate(&self) -> rho_sdk::ContextEstimate {
        self.built.session.context_estimate()
    }

    /// Continues the conversation from `node` of the session's saved tree.
    /// On error the session keeps the conversation it had.
    pub async fn select_node(
        &mut self,
        node: &NodeId,
        process_config: &Config,
    ) -> Result<(), SelectNodeError> {
        let stored = self
            .storage
            .file()
            .cloned()
            .ok_or(SelectNodeError::Unsaved)?;
        let read = |error: anyhow::Error| SelectNodeError::Change(SettingChangeError::Apply(error));
        // What runs the conversation at `node`: `None` when the tree has no
        // such node.
        let runtime = stored
            .with_session_tree(|tree| {
                if tree.node(node).is_none() {
                    return Ok(None);
                }
                tree.runtime_at(node).map(Some)
            })
            .map_err(read)?;
        match runtime {
            None => return Err(SelectNodeError::UnknownNode(node.clone())),
            Some(rho_protocol::AgentRuntime::Rho) => {}
            Some(runtime) => return Err(SelectNodeError::OtherRuntime(runtime)),
        }
        let (conversation, selection) = stored
            .snapshot_for_node(
                node,
                self.built.provider.identity(),
                prompt_cache_key(stored.id()),
            )
            .await
            .map_err(read)?;
        let continuation = super::persistent::Continuation::load(&conversation);
        let previous = self.built.session.snapshot();
        // Each point runs on the instructions it had, not those a later
        // compaction moved the session to.
        let previous_instructions = self
            .instructions_at(&stored, node, &conversation)
            .map_err(read)?
            .map(|instructions| self.replace_instructions(instructions));
        if let Err(error) = self.rebuild_onto(conversation, process_config).await {
            previous_instructions.map(|previous| self.replace_instructions(previous));
            return Err(SelectNodeError::Change(error));
        }
        if let Err(error) = stored.select_prepared(selection) {
            // The file still continues from the old leaf; so must the
            // runtime.
            previous_instructions.map(|previous| self.replace_instructions(previous));
            let error = match self.rebuild_onto(previous, process_config).await {
                Ok(()) => error,
                Err(rollback) => error.context(format!("rollback failed: {rollback}")),
            };
            return Err(SelectNodeError::Change(SettingChangeError::Apply(error)));
        }
        self.continuation = continuation;
        // Later turns continue another conversation, not the compacted one.
        self.built.diagnostics.end_compaction_follow_up();
        self.resume_on_writer(process_config).await;
        Ok(())
    }

    /// Moves the session to the model that wrote what of its conversation
    /// the session's model cannot read, when that model reads all of it and
    /// the session can switch to it, so the node's conversation goes on
    /// unchanged rather than handed off. A session whose model reads all of
    /// it keeps its model; otherwise it stays as it is, for the next turn
    /// to hand off from.
    async fn resume_on_writer(&mut self, process_config: &Config) {
        let Some(writer) = self
            .unreadable_writer()
            .filter(|writer| self.reads_all(writer))
        else {
            return;
        };
        let auths = crate::app::session_options::available_auths(self.credentials()).await;
        let Some((selection, origin)) = self.writer_selection(&writer, process_config, &auths)
        else {
            return;
        };
        if let Err(error) = self.switch_model(&selection, origin, process_config).await {
            tracing::warn!(target: "rho_coding_agent::app::session_runtime::tree",
                %error,
                provider = writer.provider,
                model = writer.model,
                "could not continue on the model that wrote this point; the next turn hands it off"
            );
            // The person can repair the file, so it is never passed over
            // silently.
            if let SettingChangeError::Apply(error) = &error {
                if error.is::<ModelPromptProblem>() {
                    self.notice_with_next_turn(Some(format!(
                        "could not continue on {}: {error}",
                        rho_providers::provider::model_reference(&writer.provider, &writer.model)
                    )));
                }
            }
            return;
        }
        if let Err(error) = self.keep_settings() {
            tracing::warn!(target: "rho_coding_agent::app::session_runtime::tree",
                error = format!("{error:#}"),
                provider = writer.provider,
                model = writer.model,
                "continues on the model that wrote this point, but could not save it; a reopen may not"
            );
        }
    }

    /// Rebuilds the runtime around `conversation`, a point of the
    /// session's tree, with the session's model and permission mode.
    async fn rebuild_onto(
        &mut self,
        conversation: rho_sdk::SessionSnapshot,
        process_config: &Config,
    ) -> Result<(), SettingChangeError> {
        let config = model_scoped_config(&self.current_model(), process_config);
        let (mode, writes) = (self.permission.mode, self.permission.writes.clone());
        self.rebuild_runtime_onto(&config, mode, writes, conversation)
            .await
    }
}

#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;
