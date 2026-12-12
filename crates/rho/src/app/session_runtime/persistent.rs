//! The setting is live only. A continuation instead belongs to the last
//! user input, even when a daemon starts another run to deliver tool results.
use std::{sync::Arc, time::SystemTime};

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

use super::{SessionRuntime, SettingChangeError};

const CUTOFF: &str = "rho.persistent_cutoff";

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    session: String,
    identity: ModelIdentity,
    cutoff: SystemTime,
}

#[derive(Clone, Default)]
pub(super) enum Continuation {
    #[default]
    Ordinary,
    Persistent {
        identity: ModelIdentity,
        turn: PersistentReasoningTurn,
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
                Self::Persistent {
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
            Self::Persistent { identity, turn } => serde_json::to_string(&Checkpoint {
                session: snapshot.session_id().to_string(),
                identity: identity.clone(),
                cutoff: turn.deadline().cutoff(),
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
            Continuation::Persistent { identity, turn }
                if *identity == self.built.provider.identity() =>
            {
                Ok(Some(turn.clone()))
            }
            _ => anyhow::bail!("cannot safely resume persistent reasoning; send a new prompt"),
        }
    }

    pub(crate) fn begin_reasoning_turn(
        &mut self,
        turn: Option<PersistentReasoningTurn>,
    ) -> anyhow::Result<()> {
        // The prompt row is durable before the SDK appends the input. A
        // different cutoff changes that snapshot even at identical history.
        if turn.is_some() || !matches!(self.continuation, Continuation::Ordinary) {
            self.built.session.advance_revision()?;
        }
        self.continuation = match turn {
            Some(turn) => {
                let identity = self.built.provider.identity();
                anyhow::ensure!(supports_persistent_reasoning(&identity), "persistent reasoning is unavailable on the effective provider; send a new prompt");
                Continuation::Persistent { identity, turn }
            }
            None => Continuation::Ordinary,
        };
        Ok(())
    }

    /// Only the SDK's conversation run sees the decorated provider. Title,
    /// compaction, cache warming and other callers keep the original.
    pub(super) fn install_reasoning_turn(&self) -> anyhow::Result<bool> {
        let Continuation::Persistent { identity, turn } = &self.continuation else {
            return Ok(false);
        };
        anyhow::ensure!(
            *identity == self.built.provider.identity(),
            "persistent reasoning provider changed; send a new prompt"
        );
        self.built.session.replace_provider(Arc::new(TurnProvider {
            inner: Arc::clone(&self.built.provider),
            turn: turn.clone(),
        }))?;
        Ok(true)
    }
}

struct TurnProvider {
    inner: Arc<dyn ModelProvider>,
    turn: PersistentReasoningTurn,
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
        self.inner.send_turn_stream(
            request,
            context.with_persistent_reasoning(self.turn.clone()),
        )
    }
}
