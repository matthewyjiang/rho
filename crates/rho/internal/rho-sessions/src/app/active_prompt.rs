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
    /// See [`crate::prompt::SystemPrompt::agent_section`].
    agent_section: Option<std::ops::Range<usize>>,
    /// Why the running model's own prompt file can't be used, for a session
    /// whose model settles only after it opens
    /// (`tools_prompt::ModelSettles::AfterOpen`).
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
            agent_section: None,
            refused: None,
            ignored: Vec::new(),
        }
    }

    pub fn from_prepared(prompt: crate::prompt::SystemPrompt) -> Self {
        Self {
            ignored: prompt.ignored_model_prompts,
            agent_section: prompt.agent_section,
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

    /// This prompt with `instructions` as its agent's, every other byte as it
    /// is: a render would also pick up instruction files read again since.
    /// `None` for a prompt with no place for them.
    pub fn with_agent_instructions(&self, instructions: &str) -> Option<Self> {
        let old = self.agent_section.clone()?;
        let mut next = self.clone();
        let SystemPrompt::Custom(system) = &mut next.system else {
            return None;
        };
        let section = crate::prompt::agent_instructions::section(instructions);
        system.replace_range(old.clone(), &section);
        if let Some(base) = next
            .sources
            .iter_mut()
            .find(|source| source.kind == crate::prompt::PromptSourceKind::Base)
        {
            base.bytes = base.bytes - old.len() + section.len();
        }
        next.agent_section = Some(old.start..old.start + section.len());
        Some(next)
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
            tracing::debug!(target: "rho_coding_agent::app::active_prompt", path = %prompt.path, mode = prompt.mode.as_str(), sha256 = %prompt.sha256, "installed model prompt");
        }
    }

    pub fn decorate(&self, snapshot: SessionSnapshot) -> SessionSnapshot {
        snapshot
            .with_metadata(KEY, serde_json::json!(self.provenance).to_string())
            .with_metadata(SOURCES_KEY, serde_json::json!(self.sources).to_string())
    }
}
