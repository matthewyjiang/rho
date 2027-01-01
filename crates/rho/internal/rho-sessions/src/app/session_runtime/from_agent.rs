//! A session's way to Rho's loop from an agent of another runtime, which keeps
//! its conversation itself. No runtime is built for it: the session opens on
//! Rho's loop as any saved one does, once [`RhoSuccessor::save`] wrote the
//! handoff's node, which holds all the open reads.
//!
//! The history the next model starts from is the one Rho keeps of the session:
//! each prompt and final reply, a summary in front. The agent's own model
//! writes that summary in the conversation it had, which knows more; when it
//! can't, as out of usage, the configured compaction model, then the model the
//! session moves to, write it from the prompts and replies.

use std::{path::Path, sync::Arc};

use rho_protocol::{AgentRuntime, CompactionCounts, ContextHandoff, HandoffSide, ModelRef};
use rho_providers::model::catalog::ModelSelection;
use rho_sdk::{
    model::{context::estimate_context_tokens, Message},
    CancellationToken, CompactionRequest, Error, SessionId,
};

use super::{
    ensure_auto_classifier_model,
    prompt_gate::ActiveWork,
    ran_on,
    saved_settings::{saved_settings, SavedSettings, SettingsRecord},
    switch::{build_on, selection_config, BuiltSelection},
    ChildChoice, PromptScope, SessionHandle, SettingChangeError,
};
use crate::{
    app::{
        claude_summary_model::{ClaudeSummaryModel, Reads},
        model_compactor::{IncomingModel, Outgoing},
        runtime_builder::{build_compaction, CompactionSetup},
    },
    compaction::{CompactionConfig, CompactionScope},
    config::{AuthOrigin, Config},
    diagnostics::RuntimeDiagnostics,
    session::{EngineHandoff, Session as StoredSession},
    session_environment::SessionEnvironment,
    tools::todo::TodoState,
    usage::Ledger,
};
use rho_other_agents::permission::PermissionMode;

/// A session as its agent leaves it.
pub struct AgentsSession<'a> {
    pub stored: &'a StoredSession,
    /// Its prompts and replies, as Rho keeps them.
    pub history: &'a [Message],
    /// Claude's own id of the conversation; `None` when it never began.
    pub conversation: Option<String>,
    /// The Claude model it ran on; `None` for the one Claude picks.
    pub model: Option<String>,
    pub environment: &'a SessionEnvironment,
    /// Where what the summary uses is recorded.
    pub ledger: Ledger,
}

/// Rho's loop on a model, ready to take a session over from its agent.
pub struct RhoSuccessor {
    built: BuiltSelection,
    settings: SavedSettings,
}

/// A handoff written and not saved yet.
pub struct TakenOver {
    history: Vec<Message>,
    /// Whether its summary was written now, of what the agent did, which may
    /// have been the steps of the checklist Rho's loop left.
    summarized: bool,
    counts: CompactionCounts,
    handoff: ContextHandoff,
}

impl RhoSuccessor {
    /// Builds what `session` runs on once `selection`, whose auth came from
    /// `origin`, takes it over in `mode`, under `config`, its agent's own if it
    /// has one, read from `config_path`. It keeps the effort and fast mode it
    /// had on Rho's loop before, if any. In Auto with no classifier that can
    /// run, it goes to the closest stricter mode ([`Self::permission_mode`]).
    /// Changes nothing.
    pub async fn ready(
        session: &AgentsSession<'_>,
        (selection, origin): (&ModelSelection, AuthOrigin),
        mode: PermissionMode,
        config: &Config,
        config_path: &Path,
    ) -> Result<Self, SettingChangeError> {
        // One that does not read is what the reopen leaves to the config too.
        let kept = saved_settings(session.stored).ok().flatten();
        let reasoning = kept
            .as_ref()
            .map_or(config.reasoning, SavedSettings::reasoning);
        let proxy = config.providers.proxy().map(|profile| profile.base_url);
        let mut config =
            selection_config((selection, origin), reasoning, config, config_path, proxy)?;
        let credentials = session.environment.credentials();
        config.permission_mode = mode;
        if let Err(error) = ensure_auto_classifier_model(&config, credentials.as_ref()) {
            let stricter = PermissionMode::ALL
                .into_iter()
                .filter(|other| *other != PermissionMode::Auto);
            config.permission_mode = mode
                .closest_at_least_as_strict(stricter)
                .ok_or(SettingChangeError::Apply(error))?;
        }
        let fast_mode = kept.map_or(config.fast_mode, |kept| kept.fast_mode());
        let settings =
            SavedSettings::named_by(&config, fast_mode).map_err(SettingChangeError::Apply)?;
        let built = build_on(config, config_path, credentials).await?;
        Ok(Self { built, settings })
    }

    /// The mode the session runs in once it moved.
    pub fn permission_mode(&self) -> PermissionMode {
        self.built.config.permission_mode
    }

    /// The model it moves to.
    pub fn side(&self) -> HandoffSide {
        let chosen = self
            .built
            .config
            .conversation_model
            .as_ref()
            .map(|chosen| ModelRef {
                provider: chosen.provider.clone(),
                model: chosen.model.clone(),
            });
        HandoffSide::new(AgentRuntime::Rho, chosen)
    }

    /// Has `session`'s conversation handed off as `handoff` says, within
    /// `prompt`; `None` when it was cancelled first. With no reply since a
    /// handoff brought it to the agent, as when the agent is out of usage too,
    /// that handoff's summary still says it all and nothing is asked.
    pub async fn take_over(
        &self,
        session: &AgentsSession<'_>,
        handoff: ContextHandoff,
        prompt: &PromptScope,
    ) -> anyhow::Result<Option<TakenOver>> {
        let history = session.history.to_vec();
        let taken = |history: Vec<Message>, summarized, cost_usd_micros| {
            let summary = history.iter().rev().find_map(|message| match message {
                Message::CompactionSummary(summary) => Some(summary.text.clone()),
                _ => None,
            });
            let tokens = |messages: &[Message]| estimate_context_tokens(messages, &[]);
            let count = |messages: &[Message]| messages.len() as u64;
            let counts = CompactionCounts {
                previous_messages: count(session.history),
                current_messages: count(&history),
                previous_tokens: tokens(session.history),
                current_tokens: tokens(&history),
                cost_usd_micros,
            };
            TakenOver {
                counts,
                handoff: match summary {
                    Some(summary) => handoff.clone().with_summary(summary),
                    None => handoff.clone(),
                },
                history,
                summarized,
            }
        };
        if CompactionScope::Handoff.partition(&history, &[]).is_none() {
            return Ok(Some(taken(
                history, /*summarized*/ false, /*cost_usd_micros*/ None,
            )));
        }
        let cancel = CancellationToken::new();
        prompt.activate(ActiveWork::command(cancel.clone()));
        let config = &self.built.config;
        let outgoing = match session.conversation {
            Some(_) => Outgoing::Writer,
            None => Outgoing::Unavailable,
        };
        let (writer, _) = build_compaction(CompactionSetup {
            provider: Arc::new(ClaudeSummaryModel {
                model: session.model.clone(),
                reads: match &session.conversation {
                    Some(id) => Reads::Conversation(id.clone()),
                    None => Reads::Transcript,
                },
                cwd: session.stored.cwd().to_path_buf(),
                environment: session.environment.current(),
            }),
            tool_specs: Vec::new(),
            reasoning: config.reasoning,
            compaction: CompactionConfig::from(config),
            context_window: None,
            usage_recording: session.ledger.recording().await,
            diagnostics: RuntimeDiagnostics::new(config, session.ledger),
            recall: None,
            next_prompt: Default::default(),
            todo: None,
            credentials: session.environment.credentials(),
        });
        let id = SessionId::from_string(session.stored.id().to_owned())?;
        let writer = writer.for_session(id, session.stored.cwd());
        let incoming = IncomingModel {
            provider: Arc::clone(&self.built.provider),
            reasoning: config.reasoning,
        };
        let request = CompactionRequest::new(history, cancel);
        match writer.hand_off(request, &incoming, outgoing).await {
            Ok(output) => Ok(Some(taken(
                output.messages().to_vec(),
                /*summarized*/ true,
                output.usage().cost_usd_micros,
            ))),
            Err(Error::Cancelled) => Ok(None),
            Err(error) => {
                let message = format!("could not compact context: {error}");
                Err(anyhow::Error::new(error).context(message))
            }
        }
    }

    /// Saves what `taken` left as the node from which `session` opens on
    /// Rho's loop, in the settings it runs with there, with `children` as what
    /// the sessions it starts open with.
    pub fn save(
        self,
        session: &AgentsSession<'_>,
        taken: &TakenOver,
        children: &ChildChoice,
    ) -> anyhow::Result<()> {
        let auth = self.built.config.require_conversation_model()?.auth.clone();
        let settings = SettingsRecord::Keep(self.settings);
        session.stored.save_engine_handoff(
            EngineHandoff {
                history: &taken.history,
                model: self.built.provider.identity(),
                counts: &taken.counts,
                handoff: &taken.handoff,
            },
            |snapshot| {
                let snapshot = settings.decorate(ran_on::decorate(&auth, snapshot));
                let snapshot = match taken.summarized {
                    true => TodoState::default().decorate(snapshot),
                    false => snapshot,
                };
                children.saved().decorate(snapshot)
            },
        )
    }
}

impl TakenOver {
    pub fn counts(&self) -> &CompactionCounts {
        &self.counts
    }

    /// What it moves the session between, with the summary.
    pub fn handoff(&self) -> &ContextHandoff {
        &self.handoff
    }
}

impl SessionHandle {
    /// A prompt of its own for a change of a session no runtime runs, so the
    /// session's cancel reaches it.
    pub fn begin_change(&self) -> PromptScope {
        PromptScope::begin(self)
    }
}
