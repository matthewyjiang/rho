//! `/compact`: compact history between turns and save the result, for the
//! host to report however it shows compactions (ACP, for one, as a
//! compaction card).

use std::sync::Arc;

use rho_sdk::{CancellationToken, CompactionOutcome};

use super::{
    instructions::NextInstructions,
    prompt_gate::ActiveWork,
    saved_settings::{SavedSettings, SettingsRecord},
    PromptScope, SessionRuntime,
};
use crate::{
    app::runtime_builder::CompactionSetup, compaction::CompactionConfig, config::Config,
    display_transcript::INSTRUCTIONS_UPDATED, session::tree::HandoffAgent,
};

impl SessionRuntime {
    /// Compacts within `prompt`, with optional `instructions` on what to
    /// keep, and saves the result; `None` when it was cancelled first. A
    /// failure on the provider's credentials has the next prompt renew them.
    pub async fn compact(
        &mut self,
        prompt: &PromptScope,
        instructions: Option<String>,
    ) -> anyhow::Result<Option<SavedCompaction>> {
        self.saved_start()?;
        let next = self.prepare_instructions().await;
        let result = self
            .compact_and_save(prompt, instructions, CompactionKind::Asked, next)
            .await;
        self.note_credential_failure(&result);
        result
    }

    /// What the session's compactor is built from: its provider, tools and
    /// recall, with `config`'s compaction settings, at `reasoning`.
    pub(super) fn compaction_setup(
        &self,
        config: &Config,
        reasoning: rho_sdk::ReasoningLevel,
    ) -> CompactionSetup {
        CompactionSetup {
            provider: Arc::clone(&self.built.provider),
            tool_specs: self.built.tools.specs(),
            reasoning,
            compaction: CompactionConfig::from(config),
            context_window: self.configured_context_window(),
            usage_recording: self.built.runtime.usage_recording(),
            diagnostics: self.built.diagnostics.clone(),
            recall: self.built.tools.recall_store(),
            next_prompt: self.built.next_prompt.clone(),
            todo: Some(self.built.tools.todo_state()),
            credentials: self.built.tools.credentials(),
        }
    }

    /// The text of the summary the session's history starts from, if any.
    fn latest_summary(&self) -> Option<String> {
        self.built
            .session
            .history()
            .into_iter()
            .rev()
            .find_map(|message| match message {
                rho_sdk::model::Message::CompactionSummary(summary) => Some(summary.text),
                _ => None,
            })
    }

    /// The SDK commits replacement history before `compact` returns, so the
    /// work runs as a task: a cancel aborts it only while it is still running.
    /// A task that already finished has committed, and its outcome is saved
    /// like any other, as the TUI's abort does. The node saved says what
    /// `kind` of compaction it is, and a handoff's records the settings the
    /// session switches to in place of its current ones. A committed
    /// one moves the session to `next`, which its caller prepared.
    pub(super) async fn compact_and_save(
        &mut self,
        prompt: &PromptScope,
        instructions: Option<String>,
        kind: CompactionKind,
        mut next: NextInstructions,
    ) -> anyhow::Result<Option<SavedCompaction>> {
        let cancel = CancellationToken::new();
        prompt.activate(ActiveWork::command(cancel.clone()));
        let session = self.built.session.clone();
        let mut task = tokio::spawn(async move {
            match instructions {
                Some(instructions) => session.compact_with_instructions(instructions).await,
                None => session.compact().await,
            }
        });
        let joined = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                task.abort();
                (&mut task).await
            }
            joined = &mut task => joined,
        };
        let outcome = match joined {
            // Keep the typed error in the chain, so a refused credential
            // still asks the host to sign in.
            Ok(outcome) => outcome.map_err(|error| {
                let message = format!("could not compact context: {error}");
                anyhow::Error::new(error).context(message)
            })?,
            Err(error) if error.is_cancelled() => return Ok(None),
            Err(error) => return Err(anyhow::anyhow!("could not compact context: {error}")),
        };
        let instructions_updated = self.adopt_instructions(&mut next);
        let mut state = self.durable_state();
        let quiet = matches!(kind, CompactionKind::Quiet);
        let handoff = match kind {
            CompactionKind::Handoff(node) => {
                let HandoffNode {
                    handoff,
                    settings,
                    agent,
                } = *node;
                match settings {
                    NodeSettings::SwitchTo(settings) => {
                        state.settings = SettingsRecord::Keep(settings);
                    }
                    NodeSettings::AsTheyStand => {}
                }
                Some((handoff, agent))
            }
            CompactionKind::Asked | CompactionKind::Quiet => None,
        };
        let snapshot = state.decorate(self.built.session.snapshot());
        // Kept with the handoff, so a replay and the tree show the summary
        // of that handoff rather than the session's latest.
        let handoff = handoff.map(|(handoff, agent)| match self.latest_summary() {
            Some(summary) => (handoff.with_summary(summary), agent),
            None => (handoff, agent),
        });
        // An ephemeral session has nothing to save.
        let saved = self.stored().and_then(|stored| {
            stored.map_or(Ok(()), |stored| {
                state.started_sessions.commit(snapshot, |snapshot| {
                    stored.save_compaction_snapshot(snapshot, &[], &outcome, handoff.clone(), quiet)
                })
            })
        });
        if let Err(error) = saved {
            // Live history, compaction accounting, and metadata already
            // moved on; refuse later prompts rather than run against
            // state a reload would not see.
            self.unsaved_compaction = true;
            return Err(error.context("could not save compacted context"));
        }
        // Saved, so the follow-up starts. A failed save refuses later
        // prompts above, so nothing would follow it.
        self.built.diagnostics.compaction_committed();
        Ok(Some(SavedCompaction {
            outcome,
            handoff: handoff.map(|(handoff, _)| handoff),
            instructions_updated,
        }))
    }
}

/// What a compaction [`SessionRuntime::compact_and_save`] runs is for.
pub(super) enum CompactionKind {
    /// Someone asked for it, as `/compact` does.
    Asked,
    /// The session was quiet (see `quiet_compaction`): no activity of it.
    Quiet,
    Handoff(Box<HandoffNode>),
}

/// What [`SessionRuntime::compact_and_save`] saves a handoff's node with.
pub(super) struct HandoffNode {
    /// What the handoff moves the session between.
    pub(super) handoff: rho_protocol::ContextHandoff,
    /// What it records of the session's settings. The rest of the node's
    /// state, its provider and auth among it, is the session's as it
    /// summarizes: only settings say what a reopen runs on.
    pub(super) settings: NodeSettings,
    /// Which agent runs the session on the runtime it moves to.
    pub(super) agent: HandoffAgent,
}

/// What a handoff's node records of the session's settings.
pub(super) enum NodeSettings {
    /// Those the session switches to, not as they stand while it
    /// summarizes (see [`SessionRuntime::settings_after_switch`]), so a
    /// reopen before the switch saves them lands on the new model.
    SwitchTo(SavedSettings),
    /// Those it has: the handoff keeps the session on its model, as one
    /// before a turn does.
    AsTheyStand,
}

/// A compaction [`SessionRuntime::compact_and_save`] saved, with the
/// handoff it was saved as, its summary written, when it is one.
pub struct SavedCompaction {
    pub outcome: CompactionOutcome,
    pub handoff: Option<rho_protocol::ContextHandoff>,
    /// Whether it moved the session to its agent's current instructions.
    pub(crate) instructions_updated: bool,
}

impl SavedCompaction {
    /// The line its clients see after it, if any.
    pub fn notice(&self) -> Option<rho_protocol::SessionEvent> {
        self.instructions_updated
            .then(|| rho_protocol::SessionEvent::Notice {
                text: INSTRUCTIONS_UPDATED.to_owned(),
            })
    }
}
