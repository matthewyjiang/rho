//! One host-owned prompt state. Loaded overlay bytes live only until explicit
//! replacement/recovery; durable recovery uses assembled history and metadata,
//! never a file whose contents may have changed since the snapshot was saved.

use rho_sdk::{SessionSnapshot, SystemPrompt};

use crate::{
    diagnostics::RuntimeDiagnostics,
    prompt::{
        model_prompts::{ModelPrompt, ModelPromptProblem},
        PromptSource,
    },
    tools::advisor::AdvisorSessionStore,
};

use super::model_prompt_metadata::{ModelPromptProvenance, KEY};

const SOURCES_KEY: &str = "rho.prompt_sources";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ActivePrompt {
    pub system: SystemPrompt,
    pub provenance: Option<ModelPromptProvenance>,
    /// Only fresh startup hydration may re-render these cached bytes. A saved
    /// fingerprint is deliberately not reconstructed as a fictitious file.
    pub loaded: Option<ModelPrompt>,
    sources: Vec<PromptSource>,
    /// Why the running model's own prompt file can't be used, for a session
    /// still opening: a reopened one may yet move to the model its file
    /// keeps. A session that stays on this model must not open
    /// (`BuiltSession::with_usable_model_prompt`).
    pub refused: Option<ModelPromptProblem>,
    /// Problems with other models' prompt files, for the session to report.
    pub ignored: Vec<ModelPromptProblem>,
}

impl ActivePrompt {
    pub fn new(
        system: SystemPrompt,
        loaded: Option<ModelPrompt>,
        sources: Vec<PromptSource>,
    ) -> Self {
        Self {
            system,
            provenance: loaded.as_ref().map(ModelPromptProvenance::from),
            loaded,
            sources,
            refused: None,
            ignored: Vec::new(),
        }
    }

    pub fn from_prepared(prompt: crate::prompt::SystemPrompt) -> Self {
        Self {
            ignored: prompt.ignored_model_prompts,
            ..Self::new(
                SystemPrompt::Custom(prompt.text),
                prompt.model_prompt,
                prompt.sources,
            )
        }
    }

    /// The prompt of a session that must not stay on its model, whose own
    /// prompt file has `problem`.
    pub fn refusing(mut self, problem: ModelPromptProblem) -> Self {
        self.refused = Some(problem);
        self
    }

    /// Keep host-added instructions and their source accounting together.
    pub fn append_retained(&mut self, text: &str) {
        if let SystemPrompt::Custom(system) = &mut self.system {
            system.push_str(text);
            if let Some(base) = self
                .sources
                .iter_mut()
                .find(|source| source.kind == crate::prompt::PromptSourceKind::Base)
            {
                base.bytes += text.len();
            }
        }
    }

    /// All hosts adopt through here so advisor context and diagnostics cannot
    /// retain the old executor prompt after history changes.
    pub fn adopt(
        &mut self,
        next: Self,
        diagnostics: &RuntimeDiagnostics,
        advisor: Option<&AdvisorSessionStore>,
    ) {
        next.install(diagnostics, advisor);
        *self = next;
    }

    pub fn install(&self, diagnostics: &RuntimeDiagnostics, advisor: Option<&AdvisorSessionStore>) {
        diagnostics.update_prompt_sources(self.sources.clone());
        if let Some(advisor) = advisor {
            advisor.bind_system_prompt(match &self.system {
                SystemPrompt::Custom(text) => Some(text.clone()),
                _ => None,
            });
        }
        if let Some(prompt) = &self.provenance {
            tracing::debug!(path = %prompt.path, mode = prompt.mode.as_str(), sha256 = %prompt.sha256, "installed model prompt");
        }
    }

    pub fn decorate(&self, snapshot: SessionSnapshot) -> SessionSnapshot {
        snapshot
            .with_metadata(KEY, serde_json::json!(self.provenance).to_string())
            .with_metadata(SOURCES_KEY, serde_json::json!(self.sources).to_string())
    }
}
