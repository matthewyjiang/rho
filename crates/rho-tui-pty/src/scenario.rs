//! Scripted scenario runner.

use std::{net::TcpListener, path::PathBuf};

use anyhow::{Context, Result};

use crate::{
    artifacts::ArtifactWriter,
    env::{resolve_rho_binary, IsolatedHome, RhoLaunchPlan},
    harness::{PtyHarness, WaitTimeout},
    keys::Key,
    pty::PtySize,
    timing::TimingSummary,
};

/// One bounded action or assertion inside a scenario.
#[derive(Clone, Debug)]
pub enum Step {
    /// Names what follows, and is where `--shots` takes its pictures. See
    /// [`PtyHarness::set_phase`].
    Phase(&'static str),
    WaitText {
        text: &'static str,
        timeout: WaitTimeout,
    },
    WaitTextGone {
        text: &'static str,
        timeout: WaitTimeout,
    },
    /// Paced plain keys, for the composer. See [`PtyHarness::type_text`].
    TypeText(&'static str),
    /// One burst of plain keys, for fields without paste-burst detection.
    /// See [`PtyHarness::type_into_field`].
    TypeIntoField(&'static str),
    SubmitText(&'static str),
    Key(Key),
    Paste(&'static str),
    Resize {
        rows: u16,
        cols: u16,
    },
    AssertText(&'static str),
    /// Fails if the text is on screen now. Use it after a positive wait on a
    /// frame that must already have removed the text.
    AssertTextGone(&'static str),
    AssertRawContains(&'static str),
    /// Close the stalled listener, failing pending requests.
    ReleaseListener,
    ExitCommand,
    CtrlCExit,
    WaitExit {
        timeout: WaitTimeout,
    },
    Custom(fn(&mut PtyHarness) -> Result<()>),
}

/// Named scenario definition.
#[derive(Clone, Debug)]
pub struct Scenario {
    pub id: &'static str,
    pub description: &'static str,
    pub size: PtySize,
    pub setup: Option<fn(&IsolatedHome) -> Result<()>>,
    /// Extra environment pairs layered on the matrix launch plan, for scenarios
    /// that need a startup state the isolated home cannot express.
    pub env: &'static [(&'static str, &'static str)],
    /// Extra CLI args for the matrix launch plan.
    pub args: &'static [&'static str],
    /// What the terminal answers an XTVERSION query (`CSI > q`) with, such
    /// as `kitty(0.36.0)`; `None` leaves it unanswered.
    pub xtversion: Option<&'static str>,
    pub steps: &'static [Step],
    pub smoke: bool,
}

impl Scenario {
    /// Builds a scenario with no home setup hook.
    pub const fn new(
        id: &'static str,
        description: &'static str,
        size: PtySize,
        steps: &'static [Step],
        smoke: bool,
    ) -> Self {
        Self {
            id,
            description,
            size,
            setup: None,
            env: &[],
            args: &[],
            xtversion: None,
            steps,
            smoke,
        }
    }

    pub const fn with_xtversion(mut self, reply: &'static str) -> Self {
        self.xtversion = Some(reply);
        self
    }

    pub const fn with_setup(mut self, setup: fn(&IsolatedHome) -> Result<()>) -> Self {
        self.setup = Some(setup);
        self
    }

    pub const fn with_env(mut self, env: &'static [(&'static str, &'static str)]) -> Self {
        self.env = env;
        self
    }

    pub const fn with_args(mut self, args: &'static [&'static str]) -> Self {
        self.args = args;
        self
    }
}

#[derive(Clone, Debug)]
pub struct ScenarioOutcome {
    pub id: String,
    pub passed: bool,
    pub message: String,
    pub timing: TimingSummary,
    pub artifact_dir: Option<PathBuf>,
}

/// Runs scenarios against a resolved Rho binary.
pub struct ScenarioRunner {
    pub binary: PathBuf,
    pub artifact_root: Option<PathBuf>,
    pub record_timing: bool,
}

impl ScenarioRunner {
    pub fn new(binary: PathBuf) -> Self {
        let binary = binary.canonicalize().unwrap_or(binary);
        Self {
            binary,
            artifact_root: None,
            record_timing: false,
        }
    }

    pub fn from_env() -> Result<Self> {
        Ok(Self::new(resolve_rho_binary()?))
    }

    pub fn with_artifacts(mut self, root: impl Into<PathBuf>) -> Self {
        self.artifact_root = Some(root.into());
        self
    }

    pub fn with_timing(mut self, enabled: bool) -> Self {
        self.record_timing = enabled;
        self
    }

    pub fn run(&self, scenario: &Scenario) -> Result<ScenarioOutcome> {
        let mut home = IsolatedHome::new()?;
        if let Some(setup) = scenario.setup {
            setup(&home)?;
        }
        let mut listener = home.stalled_listener.take();
        let mut plan = RhoLaunchPlan::matrix(&self.binary, &home, scenario.size);
        for (key, value) in scenario.env {
            plan = plan.with_env(*key, *value);
        }
        for arg in scenario.args {
            plan = plan.with_arg(*arg);
        }
        if let Some(reply) = scenario.xtversion {
            plan = plan.with_xtversion(reply);
        }
        let mut harness = PtyHarness::spawn_named(&plan, scenario.id)?;
        harness.enable_timing(self.record_timing);
        if let Some(root) = &self.artifact_root {
            harness.set_artifact_writer(ArtifactWriter::new(root));
        }

        let mut exited = false;
        let result = (|| -> Result<()> {
            for step in scenario.steps {
                if matches!(
                    step,
                    Step::ExitCommand | Step::CtrlCExit | Step::WaitExit { .. }
                ) {
                    exited = true;
                }
                apply_step(&mut harness, &mut listener, step)?;
            }
            if !exited && harness.is_running() {
                harness.quit_with_exit_command()?;
            }
            Ok(())
        })();

        match result {
            Ok(()) => Ok(ScenarioOutcome {
                id: scenario.id.into(),
                passed: true,
                message: "ok".into(),
                timing: harness.timing().clone(),
                artifact_dir: None,
            }),
            Err(error) => {
                if harness.is_running() {
                    let _ = harness.kill();
                }
                Ok(ScenarioOutcome {
                    id: scenario.id.into(),
                    passed: false,
                    message: format!("{error:#}"),
                    timing: harness.timing().clone(),
                    artifact_dir: self.artifact_root.clone(),
                })
            }
        }
    }
}

fn apply_step(
    harness: &mut PtyHarness,
    listener: &mut Option<TcpListener>,
    step: &Step,
) -> Result<()> {
    match step {
        Step::Phase(name) => {
            harness.set_phase(*name);
            Ok(())
        }
        Step::WaitText { text, timeout } => harness.wait_for_text(text, *timeout),
        Step::WaitTextGone { text, timeout } => harness.wait_for_text_gone(text, *timeout),
        Step::TypeText(text) => harness.type_text(text),
        Step::TypeIntoField(text) => harness.type_into_field(text),
        Step::SubmitText(text) => harness.submit_text(text),
        Step::Key(key) => harness.inject_key(key),
        Step::Paste(text) => harness.paste(text),
        Step::Resize { rows, cols } => harness.resize_and_wait_repaint(*rows, *cols),
        Step::AssertText(text) => harness.assert_screen_contains(text),
        Step::AssertTextGone(text) => harness.assert_screen_lacks(text),
        Step::AssertRawContains(text) => harness.assert_raw_contains(text.as_bytes()),
        Step::ReleaseListener => {
            drop(listener.take().context("no stalled listener to release")?);
            Ok(())
        }
        Step::ExitCommand => {
            let code = harness.quit_with_exit_command()?;
            ensure_clean_exit(code, "ExitCommand")
        }
        Step::CtrlCExit => {
            let code = harness.quit_with_ctrl_c()?;
            ensure_clean_exit(code, "CtrlCExit")
        }
        Step::WaitExit { timeout } => {
            let code = harness.wait_for_exit(*timeout)?;
            ensure_clean_exit(code, "WaitExit")
        }
        Step::Custom(func) => func(harness),
    }
}

fn ensure_clean_exit(code: u32, step: &str) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        anyhow::bail!("{step} expected clean exit code 0, got {code}")
    }
}
