//! Model switches must activate matching instructions or leave the session usable.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::{
    assert_helpers::wait_for_turn_completion_after,
    pickers::{setup_pinned_models, OPENAI_AND_XAI_KEY_ENV},
    DEFAULT_SIZE, SETTLE, STARTUP, STREAM,
};
use crate::{
    env::IsolatedHome,
    keys::Key,
    scenario::{Scenario, Step},
    PtyHarness,
};

pub(super) const MODEL_PROMPTS_SCENARIO: Scenario = Scenario::new(
    "model_prompt_switch",
    "Switch model prompts and recover from an invalid prompt file",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText("model prompt seed"),
        Step::WaitText {
            text: "fixture response: model prompt seed",
            timeout: STREAM,
        },
        Step::Phase("replacement_prompt"),
        Step::SubmitText("/model xai/grok-4.6"),
        Step::WaitText {
            text: "Switch to xai/grok-4.6?",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "replacement.md",
            timeout: SETTLE,
        },
        Step::SubmitText("model prompt replaced"),
        Step::WaitText {
            text: "fixture response: model prompt replaced",
            timeout: STREAM,
        },
        Step::Phase("append_prompt"),
        Step::SubmitText("/model openai/gpt-5.5"),
        Step::WaitText {
            text: "Switch to openai/gpt-5.5?",
            timeout: SETTLE,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "appended.md",
            timeout: SETTLE,
        },
        Step::Phase("invalid_prompt_keeps_current_model"),
        Step::Custom(invalidate_replacement),
        Step::SubmitText("/model xai/grok-4.6"),
        // The handoff just before left nothing to hand off: no question.
        Step::WaitText {
            text: "could not switch to xai/grok-4.6",
            timeout: SETTLE,
        },
        Step::SubmitText("model prompt still usable"),
        Step::WaitText {
            text: "fixture response: model prompt still usable",
            timeout: STREAM,
        },
        // A new session builds its model prompt from disk as its first
        // prompt opens it; the failure must hand the prompt back instead of
        // exiting Rho, and the prompt goes once the file is fixed. Only the
        // file of the model it runs on can fail it: the other model's is
        // still broken once this one opens.
        Step::Phase("failed_open_keeps_the_prompt"),
        Step::Custom(wait_for_usable_turn_completion),
        Step::Custom(invalidate_appended),
        Step::SubmitText("/new"),
        Step::WaitText {
            text: "new session",
            timeout: SETTLE,
        },
        Step::SubmitText("model prompt after failed open"),
        Step::WaitText {
            text: "could not open the session",
            timeout: STREAM,
        },
        Step::AssertText("model prompt after failed open"),
        Step::Custom(restore_appended),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "fixture response: model prompt after failed open",
            timeout: STREAM,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ true,
)
.with_setup(setup)
.with_env(OPENAI_AND_XAI_KEY_ENV);

/// A model chosen before the session's first prompt names its prompt file
/// once that prompt opens the session, as a switch later in it does.
pub(super) const BEFORE_FIRST_PROMPT_SCENARIO: Scenario = Scenario::new(
    "model_prompt_before_first_prompt",
    "Name the prompt file of a model chosen before the first prompt",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText("/model xai/grok-4.6"),
        Step::WaitText {
            text: "model switched to xai/grok-4.6",
            timeout: SETTLE,
        },
        // The session opens on it with the first prompt, and says so then.
        Step::SubmitText("hello"),
        Step::WaitText {
            text: "replacement.md",
            timeout: STREAM,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup)
.with_env(OPENAI_AND_XAI_KEY_ENV);

/// The config's model has a broken prompt file, which must stop neither a
/// session on a model chosen before its first prompt, nor the next one,
/// which `/new` carries that model to.
pub(super) const BROKEN_CONFIG_MODEL_SCENARIO: Scenario = Scenario::new(
    "model_prompt_broken_for_config_model",
    "Run another model while the configured model's prompt file is broken",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText("/model xai/grok-4.6"),
        Step::WaitText {
            text: "model switched to xai/grok-4.6",
            timeout: SETTLE,
        },
        Step::SubmitText("on the chosen model"),
        Step::WaitText {
            text: "fixture response: on the chosen model",
            timeout: STREAM,
        },
        Step::Custom(wait_for_chosen_turn_completion),
        Step::SubmitText("/new"),
        Step::WaitText {
            text: "new session",
            timeout: SETTLE,
        },
        Step::SubmitText("on the carried model"),
        Step::WaitText {
            text: "fixture response: on the carried model",
            timeout: STREAM,
        },
        Step::AssertText("grok-4.6"),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup_broken_config_model)
.with_env(OPENAI_AND_XAI_KEY_ENV);

/// The prompt files, each with the model it names and its mode.
pub(super) const APPENDED: PromptFile = PromptFile {
    name: "appended.md",
    provider: "openai",
    model: "gpt-5.5",
    mode: "append",
};
pub(super) const REPLACEMENT: PromptFile = PromptFile {
    name: "replacement.md",
    provider: "xai",
    model: "grok-4.6",
    mode: "replace",
};

pub(super) struct PromptFile {
    name: &'static str,
    provider: &'static str,
    model: &'static str,
    mode: &'static str,
}

impl PromptFile {
    pub(super) fn write(&self, home: &Path) -> Result<()> {
        self.write_with_mode(home, self.mode)
    }

    /// Breaks the file while it still names its model, which is what stops
    /// that model's sessions.
    pub(super) fn write_broken(&self, home: &Path) -> Result<()> {
        self.write_with_mode(home, "invalid")
    }

    fn invalidate(&self, harness: &PtyHarness) -> Result<()> {
        self.write_broken(&home_of(harness)?)
    }

    fn restore(&self, harness: &PtyHarness) -> Result<()> {
        self.write(&home_of(harness)?)
    }

    fn write_with_mode(&self, home: &Path, mode: &str) -> Result<()> {
        let directory = home.join(".rho/model-prompts");
        std::fs::create_dir_all(&directory)?;
        let Self {
            name,
            provider,
            model,
            ..
        } = self;
        std::fs::write(
            directory.join(name),
            format!(
                "---\nprovider: {provider}\nmodel: {model}\nmode: {mode}\n---\nUse the fixture tools when requested.\n",
            ),
        )?;
        Ok(())
    }
}

fn setup(home: &IsolatedHome) -> Result<()> {
    setup_pinned_models(home)?;
    APPENDED.write(&home.home)?;
    REPLACEMENT.write(&home.home)
}

fn setup_broken_config_model(home: &IsolatedHome) -> Result<()> {
    setup(home)?;
    APPENDED.write_broken(&home.home)
}

fn wait_for_chosen_turn_completion(harness: &mut PtyHarness) -> Result<()> {
    wait_for_turn_completion_after(harness, "fixture response: on the chosen model")
}

fn wait_for_usable_turn_completion(harness: &mut PtyHarness) -> Result<()> {
    wait_for_turn_completion_after(harness, "fixture response: model prompt still usable")
}

fn home_of(harness: &PtyHarness) -> Result<PathBuf> {
    let root = harness
        .working_directory()
        .and_then(Path::parent)
        .context("matrix workspace has no isolated home parent")?;
    Ok(root.join("home"))
}

fn invalidate_replacement(harness: &mut PtyHarness) -> Result<()> {
    REPLACEMENT.invalidate(harness)
}

fn invalidate_appended(harness: &mut PtyHarness) -> Result<()> {
    APPENDED.invalidate(harness)
}

fn restore_appended(harness: &mut PtyHarness) -> Result<()> {
    APPENDED.restore(harness)
}
