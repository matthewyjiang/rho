//! The setting is live only. A continuation instead belongs to the last
//! user input, even when a daemon starts another run to deliver tool results.
use std::{
    sync::{Arc, Mutex},
    time::SystemTime,
};

use rho_providers::providers::openai::supports_persistent_reasoning;
use rho_sdk::{
    model::{ModelIdentity, ModelRequest},
    provider::{
        ModelProvider, ModelRequestOptions, NativeCompactionFuture, PersistentReasoningTurn,
        ProviderCancellationMode, ProviderFuture, ProviderTurnContext,
    },
    SessionSnapshot,
};
use serde::{Deserialize, Serialize};

use super::{PromptScope, SessionRuntime, SettingChangeError};

const CUTOFF: &str = "rho.persistent_cutoff";

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    session: String,
    identity: ModelIdentity,
    cutoff: SystemTime,
    /// A crash in the stream could have lost an earlier server deadline.
    settled: bool,
}

#[derive(Clone, Default)]
pub(super) enum Continuation {
    #[default]
    Ordinary,
    Persistent {
        identity: ModelIdentity,
        turn: PersistentReasoningTurn,
        settled: bool,
    },
    Unavailable,
}

impl Continuation {
    pub(super) fn load(snapshot: &SessionSnapshot) -> Self {
        let Some(record) = snapshot.metadata().get(CUTOFF) else {
            return Self::Ordinary;
        };
        match serde_json::from_str::<Option<Checkpoint>>(record) {
            Ok(Some(saved)) if saved.session == snapshot.session_id().to_string() => {
                if !saved.settled {
                    return Self::Unavailable;
                }
                Self::Persistent {
                    settled: true,
                    identity: saved.identity,
                    turn: PersistentReasoningTurn::resume(saved.cutoff),
                }
            }
            // Forks never inherit the parent's turn.
            Ok(_) => Self::Ordinary,
            Err(_) => Self::Unavailable,
        }
    }

    pub(super) fn decorate(&self, snapshot: SessionSnapshot) -> SessionSnapshot {
        let record = match self {
            Self::Persistent {
                identity,
                turn,
                settled,
            } => serde_json::to_string(&Checkpoint {
                session: snapshot.session_id().to_string(),
                identity: identity.clone(),
                cutoff: turn.deadline().cutoff(),
                settled: *settled,
            })
            .unwrap_or_else(|_| "unavailable".into()),
            Self::Ordinary if !snapshot.metadata().contains_key(CUTOFF) => return snapshot,
            Self::Ordinary => "null".into(),
            Self::Unavailable => "unavailable".into(),
        };
        snapshot.with_metadata(CUTOFF, record)
    }
}

impl SessionRuntime {
    pub(crate) fn persistent_reasoning(&self) -> Option<bool> {
        supports_persistent_reasoning(&self.built.provider.identity())
            .then_some(self.persistent_enabled)
    }

    pub(crate) fn set_persistent_reasoning(
        &mut self,
        enabled: bool,
    ) -> Result<(), SettingChangeError> {
        if enabled && self.persistent_reasoning().is_none() {
            return Err(SettingChangeError::Unsupported(
                "persistent reasoning requires GPT-6.3 Astra on OpenAI Responses".into(),
            ));
        }
        self.persistent_enabled = enabled;
        Ok(())
    }

    pub(super) fn provider_changed(&mut self) {
        self.turn_provider = TurnProvider::bind(&self.built);
        if self.persistent_reasoning().is_none() {
            self.persistent_enabled = false;
        }
    }

    /// Resolve the queued setting only after acquiring the runtime. The
    /// deadline itself was pinned before the wait. Never start one on wake.
    pub(crate) fn reasoning_turn(
        &self,
        fresh: Option<PersistentReasoningTurn>,
    ) -> anyhow::Result<Option<PersistentReasoningTurn>> {
        if let Some(turn) = fresh {
            return Ok(self.persistent_enabled.then_some(turn));
        }
        match &self.continuation {
            Continuation::Ordinary => Ok(None),
            Continuation::Persistent {
                identity,
                turn,
                settled: true,
            } if *identity == self.built.provider.identity() => Ok(Some(turn.clone())),
            _ => anyhow::bail!("cannot safely resume persistent reasoning; send a new prompt"),
        }
    }

    pub(crate) fn begin_reasoning_turn(&mut self, scope: &PromptScope) -> anyhow::Result<()> {
        let turn = scope.reasoning.clone();
        // The prompt row is durable before the SDK appends the input. A
        // different cutoff changes that snapshot even at identical history.
        if turn.is_some() || !matches!(self.continuation, Continuation::Ordinary) {
            self.built.session.advance_revision()?;
        }
        self.continuation = match turn {
            Some(turn) => {
                let identity = self.built.provider.identity();
                anyhow::ensure!(supports_persistent_reasoning(&identity), "persistent reasoning is unavailable on the effective provider; send a new prompt");
                Continuation::Persistent {
                    identity,
                    turn,
                    settled: false,
                }
            }
            None => Continuation::Ordinary,
        };
        Ok(())
    }

    pub(crate) fn resume_reasoning_turn(&self, scope: &mut PromptScope) -> anyhow::Result<()> {
        scope.reasoning = self.reasoning_turn(/*fresh*/ None)?;
        Ok(())
    }

    pub(super) fn settle_reasoning_turn(&mut self) -> anyhow::Result<()> {
        if let Continuation::Persistent { settled, .. } = &mut self.continuation {
            self.built.session.advance_revision()?;
            *settled = true;
        }
        Ok(())
    }

    pub(super) fn activate_reasoning(
        &mut self,
        scope: &PromptScope,
    ) -> anyhow::Result<Option<ActiveTurn>> {
        let Some(turn) = &scope.reasoning else {
            return Ok(None);
        };
        // Daemon deliveries and approved plans can run again on the same
        // budget. Invalidate the last settled cutoff before either streams.
        if let Continuation::Persistent { settled, .. } = &mut self.continuation {
            if *settled {
                *settled = false;
                self.save_state()?;
            }
        }
        let provider = self.turn_provider.as_ref().ok_or_else(|| {
            anyhow::anyhow!("persistent reasoning unavailable; send a new prompt")
        })?;
        anyhow::ensure!(
            matches!(&self.continuation, Continuation::Persistent { identity, .. } if *identity == provider.identity()),
            "persistent reasoning provider changed; send a new prompt"
        );
        *provider.active.lock().unwrap() = Some(turn.clone());
        Ok(Some(ActiveTurn(provider.clone())))
    }
}

pub(super) struct ActiveTurn(Arc<TurnProvider>);

impl Drop for ActiveTurn {
    fn drop(&mut self) {
        *self.0.active.lock().unwrap() = None;
    }
}

/// Only the SDK's conversation run sees this adapter. Bind once per provider,
/// not per run: replacing the provider invalidates calibrated token counts.
pub(super) struct TurnProvider {
    inner: Arc<dyn ModelProvider>,
    active: Mutex<Option<PersistentReasoningTurn>>,
    first: Mutex<Option<FirstRequest>>,
}

impl TurnProvider {
    pub(super) fn bind(built: &super::BuiltSession) -> Option<Arc<Self>> {
        if !supports_persistent_reasoning(&built.provider.identity()) {
            return None;
        }
        Some(Self::install(built))
    }

    fn install(built: &super::BuiltSession) -> Arc<Self> {
        let provider = Arc::new(Self {
            first: Mutex::default(),
            inner: built.provider.clone(),
            active: Mutex::default(),
        });
        built
            .session
            .replace_provider(provider.clone())
            .expect("a provider is bound only on an idle session");
        provider
    }
}

type FirstRequest = Box<dyn FnOnce() -> Option<rho_sdk::model::Message> + Send>;

pub(crate) struct RequestScope(Arc<TurnProvider>);

impl Drop for RequestScope {
    fn drop(&mut self) {
        self.0.first.lock().unwrap().take();
    }
}

impl SessionRuntime {
    /// Only the conversation stream, not estimates, compaction or background
    /// providers. Dropping the scope disarms a prompt cancelled before send.
    pub(crate) fn first_request(
        &mut self,
        source: impl FnOnce() -> Option<rho_sdk::model::Message> + Send + 'static,
    ) -> RequestScope {
        let provider = self
            .turn_provider
            .get_or_insert_with(|| TurnProvider::install(&self.built));
        *provider.first.lock().unwrap() = Some(Box::new(source));
        RequestScope(provider.clone())
    }
}

impl ModelProvider for TurnProvider {
    fn identity(&self) -> ModelIdentity {
        self.inner.identity()
    }
    fn cancellation_mode(&self) -> ProviderCancellationMode {
        self.inner.cancellation_mode()
    }
    fn honors_max_output_tokens(&self) -> bool {
        self.inner.honors_max_output_tokens()
    }
    fn native_compact<'a>(
        &'a self,
        request: ModelRequest<'a>,
        options: ModelRequestOptions,
    ) -> Option<NativeCompactionFuture<'a>> {
        self.inner.native_compact(request, options)
    }
    fn send_turn<'a>(&'a self, request: ModelRequest<'a>) -> ProviderFuture<'a> {
        self.inner.send_turn(request)
    }
    fn send_turn_stream<'a>(
        &'a self,
        request: ModelRequest<'a>,
        context: ProviderTurnContext,
    ) -> ProviderFuture<'a> {
        let context = match self.active.lock().unwrap().clone() {
            Some(turn) => context.with_persistent_reasoning(turn),
            None => context,
        };
        let source = self.first.lock().unwrap().take();
        let Some(extra) = source.and_then(|read| read()) else {
            return self.inner.send_turn_stream(request, context);
        };
        Box::pin(async move {
            let mut messages = request.messages.to_vec();
            messages.push(extra);
            self.inner
                .send_turn_stream(
                    ModelRequest {
                        messages: &messages,
                        ..request
                    },
                    context,
                )
                .await
        })
    }
}
