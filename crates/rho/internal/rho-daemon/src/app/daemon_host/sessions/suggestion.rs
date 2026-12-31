//! The person's likely next message, suggested after a turn they prompted
//! while `behavior.suggest_next_message` is on: one request, of the
//! `prompt-suggestion` agent, on the end of the conversation
//! ([`request`]), whose checked answer ([`answer`]) the session's clients
//! show in their empty message box.
//!
//! The feed keeps the suggestion and withdraws it as anything starts (see
//! `feed_suggestion.rs`). It is never saved, and a request that fails shows
//! nothing.

use rho_sessions::config::agent_keys::PROMPT_SUGGESTION_AGENT_ID;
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
use rho_sessions::{
    agent::ResolvedRhoModel,
    app::{prompt_content::text_of, session_runtime::CurrentModel},
    config::{Config, InternalAgentModelConfig, ProviderConfigs},
    session::SessionPersistence,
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
    /// `turn`, starting with `input`, if the person started it in a session
    /// that keeps a file. One in memory alone, as a side chat, whose client
    /// shows no suggestion, gets none to pay for, nor does one of the bot.
    pub(super) fn started(
        session: &LoadedSession,
        turn: &wire::TurnId,
        input: &TurnInput,
    ) -> Option<Self> {
        let TurnInput::Prompt { input, message, .. } = input else {
            return None;
        };
        if message.author != wire::PromptAuthor::Person || message.sender() != marks::Sender::Person
        {
            return None;
        }
        let saves = session.persistence == SessionPersistence::Saved;
        if !saves
            || session.bot.is_some()
            || session.jobs.prompted_by(&session.job) != Some(wire::PromptedBy::Person)
        {
            return None;
        }
        session
            .feed
            .keep_person_prompt(text_of(input.person.blocks()));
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
    /// end is told, while the turn still holds the runtime: nothing that
    /// needs it, as a compaction does, starts before the feed knows what to
    /// withdraw.
    pub(super) fn begin(self, session: &Arc<LoadedSession>) {
        if session.background.left() != WorkLeft::Nothing {
            return;
        }
        if let Some(ask) = session.feed.ask_suggestion(&self.turn) {
            tokio::spawn(self.suggest(Arc::clone(session), ask));
        }
    }

    async fn suggest(self, session: Arc<LoadedSession>, ask: SuggestionAsk) {
        let SuggestionAsk { withdrawn, person } = ask;
        // Before the read, so a change right after it is seen.
        let changed = session.settings.shared_changed.subscribe();
        let config = session.settings.agent_config().await.ok();
        let model = config
            .filter(|config| config.suggest_next_message)
            .and_then(|config| {
                let on_conversation = self
                    .conversation
                    .map(|model| (session.config().providers.clone(), model));
                model(&config, on_conversation)
            });
        let Some(model) = model else {
            session.feed.withdraw_suggestion(&withdrawn);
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
    let resolved = |providers: &ProviderConfigs, selection: &InternalAgentModelConfig| {
        ResolvedRhoModel::for_agent(PROMPT_SUGGESTION_AGENT_ID, providers, selection)
    };
    if let Some(chosen) = config.internal_agent_model(PROMPT_SUGGESTION_AGENT_ID) {
        return resolved(&config.providers, chosen);
    }
    let (providers, model) = conversation?;
    let selection = InternalAgentModelConfig::new(model.provider, model.model, model.auth);
    resolved(&providers, &selection)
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
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::suggestion", limit = ?TIME_LIMIT, "a suggested next message took too long");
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
            reasoning,
            ..
        } = &self.model;
        let auth = self.model.auth_for(self.credentials.as_ref());
        let built = tokio::select! {
            biased;
            () = self.withdrawn.cancelled() => return None,
            built = rho_sessions::credential_store::build_provider(
                providers, provider, model, *reasoning, &auth, self.credentials,
            ) => built,
        };
        let session = &self.usage.session;
        let provider = built
            .inspect_err(|error| {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::suggestion", %session, %error, "could not reach the model that suggests the next message");
            })
            .ok()?;
        let messages = request::messages(self.input);
        let usage = ProviderRequestUsageContext::for_purpose(provider.identity(), USAGE_PURPOSE)
            .with_session_id(session.clone())
            .with_workspace_path(&self.usage.workspace);
        let mut cut_off = false;
        let response = rho_sessions::usage::send_recorded_observing(
            provider.as_ref(),
            ModelRequest {
                messages: &messages,
                tools: &[],
                cancellation: self.withdrawn.clone(),
                reasoning_level: *reasoning,
                prompt_cache_key: None,
            },
            usage,
            crate::usage::ledger(cfg!(test)).recording().await,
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
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::suggestion", %session, kind = ?error.kind(), "could not suggest the next message");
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
