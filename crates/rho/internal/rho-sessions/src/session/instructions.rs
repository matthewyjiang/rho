//! The agent's instructions a compaction moved a session to: which of its
//! compactions records them, and what a point of its tree ran on.
//!
//! The header keeps the instructions a session was created with. A
//! compaction that moves it to its agent's current ones records them on its
//! own node, in the one append that saves the compacted conversation, so a
//! crash leaves the file wholly on the old ones or wholly on the new.

use std::sync::{Arc, Mutex, PoisonError};

use rho_sdk::{model::Message, SessionSnapshot};

use super::{
    tree::{NodeId, SessionTree},
    Session,
};
use rho_other_agents::prompt_policy::PromptPolicy;

/// The instructions a compaction may move the session to, with the system
/// prompt that renders them. Clones of a session share it, as a turn's step
/// saves go through one. Never cleared: a node records them only when its
/// conversation starts with that prompt, so ones no compaction took are
/// never saved.
#[derive(Clone, Debug, Default)]
pub(super) struct Prepared(Arc<Mutex<Option<(PromptPolicy, String)>>>);

impl Session {
    /// Has the save of a compacted conversation that starts with
    /// `system_prompt` record `instructions`, which it renders.
    pub(crate) fn prepare_instructions(&self, instructions: PromptPolicy, system_prompt: String) {
        *self
            .prepared_instructions
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((instructions, system_prompt));
    }

    /// A new session in `cwd` of `agent`, kept whole as a real one keeps it,
    /// that came from `origin`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn create_in_root_as(
        session_root: &std::path::Path,
        cwd: &std::path::Path,
        agent: &super::SavedAgent,
        origin: super::SessionOrigin,
    ) -> anyhow::Result<Self> {
        let id = uuid::Uuid::new_v4().to_string();
        Self::create_with_id_in_root(session_root, cwd, &id, Some(agent), origin.into())
    }

    /// The prepared instructions, when `snapshot`, saved after the active
    /// leaf of `tree`, runs on them and neither its branch nor its
    /// header says so yet.
    pub(super) fn instructions_moved_to(
        &self,
        tree: &SessionTree,
        snapshot: &SessionSnapshot,
    ) -> anyhow::Result<Option<PromptPolicy>> {
        let prepared = self
            .prepared_instructions
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some((instructions, system_prompt)) = prepared.as_ref() else {
            return Ok(None);
        };
        let runs_on_them = matches!(
            snapshot.history().first(),
            Some(Message::System(text)) if text == system_prompt
        );
        if !runs_on_them {
            return Ok(None);
        }
        let said = match tree.active_instructions()? {
            Some(moved_to) => Some(moved_to.clone()),
            None => self.stored_agent_identity()?.and_then(|agent| agent.prompt),
        };
        Ok((said.as_ref() != Some(instructions)).then(|| instructions.clone()))
    }

    /// The instructions the latest compaction on the active branch that
    /// moved the session to others moved it to; `None` when none did.
    pub(super) fn active_instructions(&self) -> anyhow::Result<Option<PromptPolicy>> {
        self.with_session_tree(|tree| Ok(tree.active_instructions()?.cloned()))
    }
}

impl SessionTree {
    /// See [`Session::active_instructions`].
    pub(crate) fn active_instructions(&self) -> anyhow::Result<Option<&PromptPolicy>> {
        match self.active_leaf_id() {
            Some(leaf) => self.instructions_at(leaf),
            None => Ok(None),
        }
    }

    /// The instructions a compaction moved the conversation at `node` to;
    /// `None` where it runs on those it was created with.
    pub(crate) fn instructions_at(&self, node: &NodeId) -> anyhow::Result<Option<&PromptPolicy>> {
        Ok(self
            .path_to(node)?
            .into_iter()
            .rev()
            .find_map(|node| node.compaction_facts()?.instructions.as_ref()))
    }
}

#[cfg(test)]
#[path = "instructions_tests.rs"]
mod tests;
