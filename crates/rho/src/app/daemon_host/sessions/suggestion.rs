//! The person's likely next message, suggested after a turn they prompted
//! while `behavior.suggest_next_message` is on: one request, of the
//! `prompt-suggestion` agent, on the end of the conversation
//! ([`request`]), whose checked answer ([`answer`]) the session's clients
//! show in their empty message box.
//!
//! The feed keeps the suggestion and withdraws it as anything starts (see
//! `feed_suggestion.rs`). It is never saved, and a request that fails shows
//! nothing.

use std::{
    sync::{Arc, Weak},
    time::Duration,
};

use rho_protocol as wire;
use rho_providers::credentials::CredentialStore;
use rho_sdk::{
    model::{ContentBlock, ModelEvent, ModelRequest, ModelResponse, ModelStopReason},
    provider::{ProviderRequestEvent, ProviderStreamEvent},
    CancellationToken, ProviderRequestUsageContext,
};
use tokio::sync::watch;

use super::{
    super::{jobs::WorkLeft, settings::ConfigStore},
    engine::Engine,
    feed::SuggestionAsk,
    marks,
    turn::TurnInput,
    LoadedSession,
};
use crate::{
    agent::{
        effective_internal_agent_reasoning, AgentRuntime, ResolvedRhoModel,
        PROMPT_SUGGESTION_AGENT_ID,
    },
    app::{session_events::text_of, session_runtime::CurrentModel},
    config::{Config, InternalAgentModelConfig, ProviderConfigs},
};

mod answer;
mod request;

/// What the usage ledger records a suggestion's request as.
const USAGE_PURPOSE: &str = "suggestion";

/// How long a suggestion may take before its request is cancelled: ten
/// times the slowest answer of the trial it shipped after, 3.0 s (#2916),
/// so it only ends a request that hangs.
const TIME_LIMIT: Duration = Duration::from_secs(30);

/// A turn under way that the person started, whose end may bring a
/// suggestion. Told as the turn starts: a turn that only delivers finished
/// background work may be recorded as the person's by its end (see
/// `jobs/registry_prompted.rs`), and brings none.
pub(super) struct PersonTurn {
    turn: wire::TurnId,
}

impl PersonTurn {
    /// `turn`, starting with `input`, if the person started it.
    pub(super) fn started(
        session: &LoadedSession,
        turn: &wire::TurnId,
        input: &TurnInput,
    ) -> Option<Self> {
        let TurnInput::Prompt {
            input,
            author: wire::PromptAuthor::Person,
            sender: marks::Sender::Person,
            ..
        } = input
        else {
            return None;
        };
        if session.jobs.prompted_by(&session.job) != Some(wire::PromptedBy::Person) {
            return None;
        }
        // The rows such a session saves do not say who wrote a message.
        if session.runtime != AgentRuntime::Rho {
            let text = text_of(input.person.blocks());
            if !text.trim().is_empty() {
                session.feed.keep_person_prompt(text);
            }
        }
        Some(Self { turn: turn.clone() })
    }

    /// The suggestion to make now that the turn ends with `outcome` on
    /// `engine`: none unless the agent finished a reply.
    pub(super) fn ended(
        self,
        outcome: Option<&wire::TurnOutcome>,
        engine: Option<&Engine>,
    ) -> Option<NextMessage> {
        let Some(wire::TurnOutcome::Answered {
            text,
            stop: wire::AnswerStop::EndTurn,
        }) = outcome
        else {
            return None;
        };
        (!text.trim().is_empty()).then(|| NextMessage {
            turn: self.turn,
            reply: text.clone(),
            conversation: engine
                .and_then(Engine::as_rho)
                .map(|runtime| runtime.current_model()),
        })
    }
}

/// A suggestion to make after a turn that ended.
pub(super) struct NextMessage {
    turn: wire::TurnId,
    reply: String,
    /// The model the conversation runs on; `None` for one another runtime
    /// than Rho's runs, which has none Rho could ask.
    conversation: Option<CurrentModel>,
}

impl NextMessage {
    /// Makes the suggestion in a task of its own, which neither holds the
    /// session's runtime nor keeps the session loaded. Call once the turn's
    /// end is told.
    pub(super) fn spawn(self, session: &Arc<LoadedSession>) {
        tokio::spawn(self.suggest(Arc::clone(session)));
    }

    async fn suggest(self, session: Arc<LoadedSession>) {
        // Before the read, so a change right after it is seen.
        let changed = session.settings.shared_changed.subscribe();
        let Ok(config) = session.settings.agent_config().await else {
            return;
        };
        if !config.suggest_next_message {
            return;
        }
        let on_conversation = self
            .conversation
            .map(|model| (session.config().providers.clone(), model));
        let Some(model) = model(&config, on_conversation) else {
            return;
        };
        if session.background.left() != WorkLeft::Nothing {
            return;
        }
        let Some(SuggestionAsk { withdrawn, person }) = session.feed.ask_suggestion(&self.turn)
        else {
            return;
        };
        let asked = Asked {
            input: request::input(&person, &self.reply),
            model,
            credentials: session.environment.credentials(),
            usage: UsageOf {
                session: session.id.clone(),
                workspace: session.workspace.clone(),
            },
            withdrawn: withdrawn.clone(),
        };
        let settings = Arc::clone(&session.settings);
        let weak = Arc::downgrade(&session);
        drop(session);
        tokio::join!(
            answer_into(&weak, asked),
            withdraw_when_off(&weak, &settings, changed, &withdrawn),
        );
    }
}

/// The model a suggestion is asked of: the one `config` has for the agent,
/// else the conversation's, on its session's providers; `None` when there is
/// neither.
fn model(
    config: &Config,
    conversation: Option<(ProviderConfigs, CurrentModel)>,
) -> Option<ResolvedRhoModel> {
    let (providers, selection) = match config.internal_agent_model(PROMPT_SUGGESTION_AGENT_ID) {
        Some(chosen) => (config.providers.clone(), chosen.clone()),
        None => {
            let (providers, model) = conversation?;
            (
                providers,
                InternalAgentModelConfig::new(model.provider, model.model, model.auth),
            )
        }
    };
    let reasoning = effective_internal_agent_reasoning(PROMPT_SUGGESTION_AGENT_ID, &selection);
    let rho = selection.rho()?;
    Some(ResolvedRhoModel {
        providers,
        provider: rho.provider.clone(),
        model: rho.model.clone(),
        auth: rho.auth.clone(),
        reasoning,
    })
}

/// One request for a suggestion.
struct Asked {
    input: String,
    model: ResolvedRhoModel,
    credentials: Arc<dyn CredentialStore>,
    usage: UsageOf,
    withdrawn: CancellationToken,
}

/// Whose usage a request is.
struct UsageOf {
    session: rho_sdk::SessionId,
    workspace: std::path::PathBuf,
}

/// Sends `asked` and shows its answer to `session`'s clients, or withdraws
/// the suggestion when there is none to show in [`TIME_LIMIT`].
async fn answer_into(session: &Weak<LoadedSession>, asked: Asked) {
    let withdrawn = asked.withdrawn.clone();
    let withdraw = || {
        if let Some(session) = session.upgrade() {
            session.feed.withdraw_suggestion(&withdrawn);
        }
    };
    let answered = asked.send();
    tokio::pin!(answered);
    let answer = tokio::select! {
        answer = &mut answered => answer,
        () = tokio::time::sleep(TIME_LIMIT) => {
            tracing::warn!(limit = ?TIME_LIMIT, "a suggested next message took too long");
            withdraw();
            // Cancelled by that, not dropped, so its usage is recorded.
            answered.await
        }
    };
    match answer.as_deref().and_then(answer::shown) {
        Some(text) => {
            if let Some(session) = session.upgrade() {
                session.feed.show_suggestion(&withdrawn, text.to_owned());
            }
        }
        None => withdraw(),
    }
}

impl Asked {
    /// The model's whole answer; `None` for one that failed, was cut off
    /// or calls a tool. A failure is logged without its message, which may
    /// quote the conversation.
    async fn send(self) -> Option<String> {
        let ResolvedRhoModel {
            providers,
            provider,
            model,
            auth,
            reasoning,
        } = &self.model;
        let built = tokio::select! {
            biased;
            () = self.withdrawn.cancelled() => return None,
            built = crate::credential_store::build_provider(
                providers, provider, model, *reasoning, auth, self.credentials,
            ) => built,
        };
        let session = &self.usage.session;
        let provider = built
            .inspect_err(|error| {
                tracing::warn!(%session, %error, "could not reach the model that suggests the next message");
            })
            .ok()?;
        let messages = request::messages(self.input);
        let usage = ProviderRequestUsageContext::for_purpose(provider.identity(), USAGE_PURPOSE)
            .with_session_id(session.clone())
            .with_workspace_path(&self.usage.workspace);
        let mut cut_off = false;
        let response = crate::usage::send_recorded_observing(
            provider.as_ref(),
            ModelRequest {
                messages: &messages,
                tools: &[],
                cancellation: self.withdrawn.clone(),
                reasoning_level: *reasoning,
                prompt_cache_key: None,
            },
            usage,
            crate::usage::default_recording().await,
            /*first_attempt_index*/ 1,
            |event| match event {
                ProviderStreamEvent::Model(ModelEvent::Stopped(ModelStopReason::MaxTokens)) => {
                    cut_off = true;
                }
                // Its answer is abandoned for the next attempt's.
                ProviderStreamEvent::Request(ProviderRequestEvent::RequestAttemptFailed {
                    ..
                }) => cut_off = false,
                _ => {}
            },
        )
        .await;
        match response {
            Ok((ModelResponse::Assistant(blocks), _)) if !cut_off => whole_text(blocks),
            Ok(_) => None,
            Err(error) => {
                if !self.withdrawn.is_cancelled() {
                    tracing::warn!(%session, kind = ?error.kind(), "could not suggest the next message");
                }
                None
            }
        }
    }
}

/// The text of an answer that is text alone.
fn whole_text(blocks: Vec<ContentBlock>) -> Option<String> {
    blocks
        .into_iter()
        .map(|block| match block {
            ContentBlock::Text(text) => Some(text),
            ContentBlock::Image(_) | ContentBlock::ToolCall(_) => None,
        })
        .collect()
}

/// Withdraws the suggestion once the setting goes off, until it is
/// withdrawn for another reason. `changed` tells each change of `settings`
/// since the suggestion read them.
async fn withdraw_when_off(
    session: &Weak<LoadedSession>,
    settings: &ConfigStore,
    mut changed: watch::Receiver<()>,
    withdrawn: &CancellationToken,
) {
    loop {
        tokio::select! {
            biased;
            () = withdrawn.cancelled() => return,
            change = changed.changed() => {
                if change.is_err() {
                    return;
                }
            }
        }
        let on = settings
            .agent_config()
            .await
            .is_ok_and(|config| config.suggest_next_message);
        if on {
            continue;
        }
        if let Some(session) = session.upgrade() {
            session.feed.withdraw_suggestion(withdrawn);
        }
        return;
    }
}
