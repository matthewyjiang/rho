//! Context handoff: a compaction that keeps nothing provider-native, so a
//! model starts from a summary it can read.
//!
//! Two things call for one:
//! - **A model switch.** Any change of model hands off; a switch that keeps
//!   the model id (an auth change, renewed credentials) keeps the history,
//!   as does one with nothing to hand off. Reasoning level and fast mode
//!   never come this way. The host runs it between
//!   [`SessionRuntime::prepare_model_switch`], which builds the new provider
//!   first so a switch that cannot be made spends no summary, and
//!   [`SessionRuntime::apply_model_switch`].
//! - **A turn about to start on history its model cannot read**
//!   ([`SessionRuntime::unreadable_handoff`]): a session saved before
//!   handoffs, one reopened on another model, or one moved to a point
//!   another model wrote. The model that wrote that history writes the
//!   summary when the session can reach it.
//! - **`/handoff [focus]`** ([`SessionRuntime::restart_handoff`]): a handoff
//!   to the session's own model, which starts it over from a full summary.
//!
//! A handoff that fails or is cancelled leaves the session on its model
//! with its history as it was.

use std::sync::Arc;

use rho_protocol::{AgentRuntime, ContextHandoff, HandoffSide, ModelRef, PermissionModeChange};
use rho_providers::model::catalog::ModelSelection;
use rho_sdk::{
    model::{handoff::omitted_message_context, Message, ModelIdentity},
    provider::ModelProvider,
    UserInput,
};

use super::{
    compact::{CompactionKind, HandoffNode, NodeSettings, SavedCompaction},
    model_context_window, model_scoped_config,
    switch::{BuiltSelection, ModelSwitch, NextProvider},
    PromptScope, SessionRuntime, UnsavedCompaction,
};
use crate::{
    app::{
        claude_summary_model::{ClaudeSummaryModel, Reads},
        model_compactor::{HandoffCompactor, IncomingModel, Outgoing},
        runtime_builder::build_compaction,
        session_options::{available_auths, resolve_model, AuthPick},
    },
    compaction::CompactionScope,
    config::{AuthOrigin, Config},
    session::tree::HandoffAgent,
};

/// A handoff the session needs, planned by
/// [`SessionRuntime::planned_handoff`] or
/// [`SessionRuntime::unreadable_handoff`].
pub struct PlannedHandoff {
    outgoing: OutgoingWriter,
    incoming: IncomingModel,
    handoff: ContextHandoff,
    /// What the handoff's node records of the session's settings.
    settings: NodeSettings,
    /// Which agent runs the session on another runtime it moves to.
    agent: HandoffAgent,
    /// What the summary should focus on, as `/handoff <focus>` says.
    instructions: Option<String>,
    /// Whether it is a quiet session's compaction and no handoff to
    /// clients and in the saved session.
    quiet: bool,
}

/// Who writes a handoff's summary first, on the session's history.
enum OutgoingWriter {
    /// The session's own model, which a switch leaves.
    Session,
    /// The model that wrote the history, which the session no longer runs.
    Writer {
        provider: Arc<dyn ModelProvider>,
        reasoning: rho_sdk::ReasoningLevel,
        context_window: Option<u64>,
    },
    /// The model that wrote the history, which the session cannot reach.
    Unavailable,
}

/// Why [`SessionRuntime::planned_handoff`] planned no handoff for a switch
/// that needs one.
#[derive(Debug, thiserror::Error)]
pub enum UnplannedHandoff {
    #[error(transparent)]
    Unsaved(#[from] UnsavedCompaction),
    /// The switch's settings, which the handoff's node records, did not
    /// read.
    #[error(transparent)]
    Settings(anyhow::Error),
}

impl PlannedHandoff {
    /// What it moves the session between, as clients see it.
    pub fn handoff(&self) -> &ContextHandoff {
        &self.handoff
    }

    /// It, as the compaction of a quiet session: nobody asked for a handoff,
    /// and it keeps the session on its model.
    pub fn into_quiet_compaction(self) -> Self {
        Self {
            quiet: true,
            ..self
        }
    }

    /// Whether it is a quiet session's compaction.
    pub fn is_quiet_compaction(&self) -> bool {
        self.quiet
    }

    /// It, moving the session from one permission mode to another as
    /// `change` says: the runtime it hands off to cannot run the session's.
    pub fn with_permission_mode_change(self, change: PermissionModeChange) -> Self {
        Self {
            handoff: self.handoff.with_permission_mode_change(change),
            ..self
        }
    }
}

impl SessionRuntime {
    /// The handoff `switch` needs, or `None` when it keeps the history: it
    /// keeps the model, or no model reply follows what a handoff keeps (see
    /// [`CompactionScope::Handoff`]), as when nothing was said yet or a
    /// handoff already ran since the last reply.
    ///
    /// History the session's model cannot read, which it never ran a turn
    /// on (see [`Self::unreadable_handoff`]), is handed off by the model
    /// that wrote it, as a turn would; a switch back to a model that reads
    /// all of it needs no handoff. A switch back to that writer when it
    /// cannot read all of it is handed off by the session's model.
    ///
    /// A switch to another model while an earlier compaction is not saved
    /// is refused, as a prompt is: the history it would start from is not
    /// the one a reopen would see.
    pub async fn planned_handoff(
        &self,
        switch: &ModelSwitch,
        process_config: &Config,
    ) -> Result<Option<PlannedHandoff>, UnplannedHandoff> {
        let next: &NextProvider = match switch {
            ModelSwitch::Model(next) => next,
            ModelSwitch::Keep | ModelSwitch::Auth(_) => return Ok(None),
        };
        // Before the history is read: an unsaved handoff's summary leaves
        // nothing to hand off, and a retry would save it as no handoff.
        if self.unsaved_compaction {
            return Err(UnsavedCompaction.into());
        }
        if !self.has_reply_to_hand_off() {
            return Ok(None);
        }
        let incoming = IncomingModel {
            provider: Arc::clone(&next.provider),
            reasoning: next.config.reasoning,
        };
        let to = rho_side(&next.model.provider, &next.model.model);
        let next_identity = next.provider.identity();
        let writer = self.unreadable_writer();
        // A switch back to the model that wrote what this one cannot read
        // keeps the history when that model reads all of it; when it does
        // not, the session's model hands off to it.
        if writer.is_some() && self.reads_all(&next_identity) {
            return Ok(None);
        }
        let writer = writer.filter(|writer| *writer != next_identity);
        let settings = NodeSettings::SwitchTo(
            self.settings_after_switch(next)
                .map_err(UnplannedHandoff::Settings)?,
        );
        let Some(writer) = writer else {
            return Ok(Some(self.own_model_handoff(incoming, to, settings)));
        };
        Ok(Some(
            self.writer_handoff(writer, incoming, to, settings, process_config)
                .await,
        ))
    }

    /// The handoff a turn needs before its first request, or `None` when
    /// the session's model reads all of its history: every provider-native
    /// block in it is one the model may be sent. Otherwise the model that
    /// wrote the latest such block hands the conversation off to the
    /// session's model (see [`Self::writer_handoff`]), which stays as it
    /// is.
    pub async fn unreadable_handoff(
        &self,
        process_config: &Config,
    ) -> Result<Option<PlannedHandoff>, UnsavedCompaction> {
        // Only replies carry provider-native blocks, and a handoff
        // summarizes every reply, so one is needed whenever a block is
        // left out.
        let Some(writer) = self.unreadable_writer() else {
            return Ok(None);
        };
        if self.unsaved_compaction {
            return Err(UnsavedCompaction);
        }
        let current = self.current_model();
        let to = rho_side(&current.provider, &current.model);
        Ok(Some(
            self.writer_handoff(
                writer,
                self.own_incoming(),
                to,
                NodeSettings::AsTheyStand,
                process_config,
            )
            .await,
        ))
    }

    /// The handoff a switch to `to`, an agent of another runtime, needs:
    /// the session's model summarizes the conversation for it, the
    /// configured compaction model when it cannot, then the one `to` names,
    /// so a session leaves a model that is out of usage or can't be reached.
    /// Rho can ask only Claude Code's; for another runtime the session's
    /// model tries again on a plain-text transcript. Another model that wrote history the
    /// session's model cannot read summarizes it, as a turn's handoff
    /// would (see [`Self::unreadable_handoff`]). Its node keeps the
    /// session's settings as they stand, and that `agent` runs it there.
    /// `None` when no model reply follows what a handoff keeps, so there is
    /// nothing to hand the agent.
    pub async fn runtime_handoff(
        &self,
        to: HandoffSide,
        agent: HandoffAgent,
        process_config: &Config,
    ) -> Result<Option<PlannedHandoff>, UnsavedCompaction> {
        if self.unsaved_compaction {
            return Err(UnsavedCompaction);
        }
        let incoming = match (to.runtime, &to.model) {
            (AgentRuntime::ClaudeCli, Some(model)) => IncomingModel {
                provider: Arc::new(ClaudeSummaryModel {
                    model: Some(model.model.clone()),
                    reads: Reads::Transcript,
                    cwd: self.cwd().to_path_buf(),
                    environment: self.build.host.environment.current(),
                }),
                reasoning: self.built.session.reasoning_level(),
            },
            _ => self.own_incoming(),
        };
        let planned = self
            .handoff_on_own_settings(to, incoming, process_config)
            .await;
        Ok(planned.map(|planned| PlannedHandoff { agent, ..planned }))
    }

    /// The latest prompt no model reply follows, which a handoff keeps out
    /// of its summary for the next model to answer.
    pub fn unanswered_prompt(&self) -> Option<UserInput> {
        let history = self.built.session.history();
        let partition = CompactionScope::Handoff.partition(&history, &[])?;
        let Message::User(blocks) = partition.kept_latest_user()? else {
            return None;
        };
        UserInput::content(blocks.to_vec()).ok()
    }

    /// The handoff `/handoff` runs: the session's model starts over from a
    /// full summary of the conversation, `instructions` saying what it
    /// should focus on. It goes from the session's model to itself, as
    /// clients see it. The session's model writes the summary, unless
    /// another model wrote history it cannot read, which that model
    /// summarizes as a turn's handoff would (see
    /// [`Self::unreadable_handoff`]). `None` when no model reply follows
    /// what a handoff keeps, as right after one.
    pub async fn restart_handoff(
        &self,
        instructions: Option<String>,
        process_config: &Config,
    ) -> Result<Option<PlannedHandoff>, UnsavedCompaction> {
        if self.unsaved_compaction {
            return Err(UnsavedCompaction);
        }
        let current = self.current_model();
        let side = rho_side(&current.provider, &current.model);
        let Some(planned) = self
            .handoff_on_own_settings(side.clone(), self.own_incoming(), process_config)
            .await
        else {
            return Ok(None);
        };
        Ok(Some(PlannedHandoff {
            handoff: ContextHandoff::new(side.clone(), side),
            instructions,
            ..planned
        }))
    }

    /// A handoff to `to` that keeps the session's settings as they stand,
    /// whose last fallback is `incoming`: written by the
    /// model that wrote history the session's model cannot read, if one
    /// did (see [`Self::writer_handoff`]), else by the session's model.
    /// `None` when no model reply follows what a handoff keeps.
    async fn handoff_on_own_settings(
        &self,
        to: HandoffSide,
        incoming: IncomingModel,
        process_config: &Config,
    ) -> Option<PlannedHandoff> {
        let settings = NodeSettings::AsTheyStand;
        if let Some(writer) = self.unreadable_writer() {
            return Some(
                self.writer_handoff(writer, incoming, to, settings, process_config)
                    .await,
            );
        }
        self.has_reply_to_hand_off()
            .then(|| self.own_model_handoff(incoming, to, settings))
    }

    /// A handoff to `to` the session's own model writes, then `incoming`
    /// as the last fallback, saved with `settings`.
    fn own_model_handoff(
        &self,
        incoming: IncomingModel,
        to: HandoffSide,
        settings: NodeSettings,
    ) -> PlannedHandoff {
        let current = self.current_model();
        PlannedHandoff {
            outgoing: OutgoingWriter::Session,
            incoming,
            handoff: ContextHandoff::new(rho_side(&current.provider, &current.model), to),
            settings,
            agent: HandoffAgent::default(),
            instructions: None,
            quiet: false,
        }
    }

    /// The session's own model, as the last to summarize a handoff.
    fn own_incoming(&self) -> IncomingModel {
        IncomingModel {
            provider: Arc::clone(&self.built.provider),
            reasoning: self.built.session.reasoning_level(),
        }
    }

    /// A handoff from `writer`, which wrote history the session's model
    /// cannot read, to `incoming`, `to` as clients see it, saved with
    /// `settings`. `writer` writes the summary when the session can run it
    /// on an auth that has credentials; otherwise the configured compaction
    /// model, then `incoming`, do.
    async fn writer_handoff(
        &self,
        writer: ModelIdentity,
        incoming: IncomingModel,
        to: HandoffSide,
        settings: NodeSettings,
        process_config: &Config,
    ) -> PlannedHandoff {
        let auths = available_auths(self.credentials()).await;
        let outgoing = match self.writer_selection(&writer, process_config, &auths) {
            Some((selection, origin)) => match self
                .build_selection(&selection, origin, process_config)
                .await
            {
                Ok(BuiltSelection {
                    provider, config, ..
                }) => OutgoingWriter::Writer {
                    context_window: model_context_window(&selection.provider, &selection.model),
                    reasoning: config.reasoning,
                    provider,
                },
                Err(error) => {
                    tracing::warn!(target: "rho_coding_agent::app::session_runtime::handoff",
                        %error,
                        provider = writer.provider,
                        model = writer.model,
                        "could not reach the model that wrote the history; another model summarizes it"
                    );
                    OutgoingWriter::Unavailable
                }
            },
            None => OutgoingWriter::Unavailable,
        };
        PlannedHandoff {
            outgoing,
            incoming,
            handoff: ContextHandoff::new(rho_side(&writer.provider, &writer.model), to),
            settings,
            agent: HandoffAgent::default(),
            instructions: None,
            quiet: false,
        }
    }

    /// Whether `model` may be sent every provider-native block of the
    /// history.
    pub(super) fn reads_all(&self, model: &ModelIdentity) -> bool {
        omitted_message_context(&self.built.session.history(), model)
            .next()
            .is_none()
    }

    /// The model that wrote the latest provider-native block of the history
    /// that the session's model may not be sent, if any.
    pub(super) fn unreadable_writer(&self) -> Option<ModelIdentity> {
        let history = self.built.session.history();
        let target = self.built.provider.identity();
        omitted_message_context(&history, &target)
            .last()
            .map(|block| block.identity.clone())
    }

    /// The selection the session would switch to `writer` with, on one of
    /// `auths`, which have credentials, the one `config` names first; and
    /// whether someone chose that auth.
    pub(super) fn writer_selection(
        &self,
        writer: &ModelIdentity,
        config: &Config,
        auths: &[String],
    ) -> Option<(ModelSelection, AuthOrigin)> {
        let current = self.current_model();
        let pick = AuthPick::for_switch(
            /*asked*/ None,
            &writer.provider,
            Some(&current),
            config,
            auths,
        );
        resolve_model(&writer.provider, &writer.model, Some(&current), pick)
            .ok()
            // The resolver falls back to the provider's default auth, which has
            // no credentials unless `auths` lists it.
            .filter(|selection| auths.contains(&selection.auth))
            .map(|selection| (selection, pick.origin()))
    }

    /// Whether a model reply follows what a handoff keeps.
    fn has_reply_to_hand_off(&self) -> bool {
        CompactionScope::Handoff
            .partition(&self.built.session.history(), &[])
            .is_some()
    }

    /// Hands the conversation off as `planned` says, within `prompt`, and
    /// saves the result as a handoff node, with the settings the session
    /// runs with once it is over, or as a quiet compaction's when it is one;
    /// `None` when it was cancelled first. The
    /// outgoing model writes the summary unless it is unavailable, then the
    /// configured compaction model, then the incoming one (see
    /// [`HandoffCompactor`]).
    /// Cancelled or failed, the session keeps its history and compactor;
    /// either way it stays on its model, which a switch then changes with
    /// [`Self::apply_model_switch`].
    pub async fn hand_off(
        &mut self,
        prompt: &PromptScope,
        planned: PlannedHandoff,
        process_config: &Config,
    ) -> anyhow::Result<Option<SavedCompaction>> {
        let PlannedHandoff {
            outgoing,
            incoming,
            handoff,
            settings,
            agent,
            instructions,
            quiet,
        } = planned;
        self.saved_start()?;
        let next = match handoff.to.runtime {
            AgentRuntime::Rho => self.prepare_instructions().await,
            // Another runtime's agent goes on with the conversation.
            _ => self.keep_instructions(),
        };
        let kind = if quiet {
            CompactionKind::Quiet
        } else {
            CompactionKind::Handoff(Box::new(HandoffNode {
                handoff,
                settings,
                agent,
            }))
        };
        let config = model_scoped_config(&self.current_model(), process_config);
        let session = self.built.session.clone();
        let (own, policy) =
            build_compaction(self.compaction_setup(&config, session.reasoning_level()));
        let own = Arc::new(own);
        let (inner, outgoing) = match outgoing {
            OutgoingWriter::Session => (Arc::clone(&own), Outgoing::Session),
            OutgoingWriter::Writer {
                provider,
                reasoning,
                context_window,
            } => {
                let mut setup = self.compaction_setup(&config, reasoning);
                setup.provider = provider;
                setup.context_window = context_window;
                (Arc::new(build_compaction(setup).0), Outgoing::Writer)
            }
            OutgoingWriter::Unavailable => (Arc::clone(&own), Outgoing::Unavailable),
        };
        session.set_compaction(
            Some(Arc::new(HandoffCompactor {
                inner,
                incoming,
                outgoing,
            })),
            policy.clone(),
        )?;
        let result = self
            .compact_and_save(prompt, instructions, kind, next)
            .await;
        self.note_credential_failure(&result);
        // The session's own compactor again; a switch replaces it with the
        // new model's.
        let restored = session.set_compaction(Some(own), policy);
        let outcome = result?;
        restored?;
        Ok(outcome)
    }

    /// A prompt of its own for a handoff a change runs between turns, so
    /// the session's cancel reaches it.
    pub fn begin_change(&self) -> PromptScope {
        PromptScope::begin(&self.handle)
    }
}

/// A side of a handoff on rho's own loop, running `provider`'s `model`.
fn rho_side(provider: &str, model: &str) -> HandoffSide {
    HandoffSide::new(
        AgentRuntime::Rho,
        Some(ModelRef {
            provider: provider.to_owned(),
            model: model.to_owned(),
        }),
    )
}

#[cfg(test)]
#[path = "handoff_tests.rs"]
mod tests;
