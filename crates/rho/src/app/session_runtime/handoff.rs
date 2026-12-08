//! Context handoff on a model switch: a compaction that keeps nothing
//! provider-native, run before the switch installs the new model, so the
//! new model starts from a summary it can read.
//!
//! The rule: any change of model hands off; a switch that keeps the model
//! id (an auth change, renewed credentials) keeps the history, as does one
//! with nothing to hand off. Reasoning level and fast mode never come this
//! way. The host runs it between [`SessionRuntime::prepare_model_switch`],
//! which builds the new provider first so a switch that cannot be made
//! spends no summary, and [`SessionRuntime::apply_model_switch`]. A handoff
//! that fails or is cancelled leaves the session on its model with its
//! history as it was.

use std::sync::Arc;

use rho_protocol::{AgentRuntime, ContextHandoff, HandoffSide, ModelRef};

use super::{
    compact::{HandoffNode, SavedCompaction},
    model_scoped_config,
    switch::{ModelSwitch, NextProvider},
    PromptScope, SessionRuntime,
};
use crate::{
    app::{
        model_compactor::{HandoffCompactor, IncomingModel},
        runtime_builder::build_compaction,
    },
    compaction::CompactionScope,
    config::Config,
};

/// A handoff [`SessionRuntime::planned_handoff`] found a switch needs.
pub(crate) struct PlannedHandoff<'a> {
    next: &'a NextProvider,
    handoff: ContextHandoff,
}

impl PlannedHandoff<'_> {
    /// What it moves the session between, as clients see it.
    pub(crate) fn handoff(&self) -> &ContextHandoff {
        &self.handoff
    }
}

impl SessionRuntime {
    /// The handoff `switch` needs, or `None` when it keeps the history: it
    /// keeps the model, or no model reply follows what a handoff keeps (see
    /// [`CompactionScope::Handoff`]), as when nothing was said yet or a
    /// handoff already ran since the last reply.
    ///
    /// A switch to another model while an earlier compaction is not saved
    /// is refused, as a prompt is: the history it would start from is not
    /// the one a reopen would see.
    pub(crate) fn planned_handoff<'a>(
        &self,
        switch: &'a ModelSwitch,
    ) -> Result<Option<PlannedHandoff<'a>>, super::UnsavedCompaction> {
        let next_provider = match switch {
            ModelSwitch::Model(next) => next,
            ModelSwitch::Keep | ModelSwitch::Auth(_) => return Ok(None),
        };
        // Before the history is read: an unsaved handoff's summary leaves
        // nothing to hand off, and a retry would save it as no handoff.
        if self.unsaved_compaction {
            return Err(super::UnsavedCompaction);
        }
        let next = &next_provider.model;
        let current = self.current_model();
        if CompactionScope::Handoff
            .partition(&self.built.session.history(), &[])
            .is_none()
        {
            return Ok(None);
        }
        let side = |provider: &str, model: &str| {
            HandoffSide::new(
                AgentRuntime::Rho,
                Some(ModelRef {
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                }),
            )
        };
        Ok(Some(PlannedHandoff {
            next: next_provider,
            handoff: ContextHandoff::new(
                side(&current.provider, &current.model),
                side(&next.provider, &next.model),
            ),
        }))
    }

    /// Hands the conversation off for `planned`'s switch and saves the
    /// result as a handoff node, which records the settings the session
    /// switches to, so a reopen before the switch saves them still lands
    /// on the new model; `None` when it was cancelled first. The
    /// outgoing model writes the summary, then the configured compaction
    /// model, then the incoming one (see [`HandoffCompactor`]). Cancelled
    /// or failed, the session keeps its history and compactor; either way
    /// it stays on its model until [`Self::apply_model_switch`].
    pub(crate) async fn hand_off(
        &mut self,
        planned: PlannedHandoff<'_>,
        process_config: &Config,
    ) -> anyhow::Result<Option<SavedCompaction>> {
        let PlannedHandoff { next, handoff } = planned;
        let node = HandoffNode {
            handoff,
            settings: self.settings_after_switch(next)?,
        };
        let config = model_scoped_config(&self.current_model(), process_config);
        let session = self.built.session.clone();
        let (compactor, policy) =
            build_compaction(self.compaction_setup(&config, session.reasoning_level()));
        let compactor = Arc::new(compactor);
        session.set_compaction(
            Some(Arc::new(HandoffCompactor {
                inner: Arc::clone(&compactor),
                incoming: IncomingModel {
                    provider: Arc::clone(&next.provider),
                    reasoning: next.config.reasoning,
                },
            })),
            policy.clone(),
        )?;
        // A prompt of its own, so the session's cancel reaches it.
        let prompt = PromptScope::begin(&self.handle);
        let result = self
            .compact_and_save(&prompt, /*instructions*/ None, Some(node))
            .await;
        drop(prompt);
        self.note_credential_failure(&result);
        // The session's own compactor again; a switch replaces it with the
        // new model's.
        let restored = session.set_compaction(Some(compactor), policy);
        let outcome = result?;
        restored?;
        Ok(outcome)
    }
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
