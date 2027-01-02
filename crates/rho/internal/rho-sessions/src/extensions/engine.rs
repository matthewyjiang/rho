//! What a command extension's functions are asked.
use super::{log, run, settings, Definition, Invocation};
use anyhow::{anyhow, bail, ensure, Context, Result};
use futures_util::FutureExt as _;
use rho_script::{
    language::{Ask, Change, Note, Shell, Stop},
    Argument, AstModule, Call, Globals, Log, Question, Run, Script, Unanswered,
};
use rho_sdk::{CancellationToken, ProcessEnvironment};
use rho_tools::CommandResult;
use serde_json::{json, Map, Value as Json};
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

// Same tripwire as the rewrite hook: RTK 1.1 took 29–42 ms per invocation.
pub(super) const DEADLINE: Duration = Duration::from_secs(2);
static GLOBALS: LazyLock<Globals> = LazyLock::new(|| rho_script::globals(rho_script::command));

pub(super) struct Loaded {
    pub definition: Definition,
    script: Script,
}

#[derive(Default)]
pub(super) struct Reply {
    pub text: Option<String>,
    pub guard: Option<Guard>,
    pub log_error: Option<anyhow::Error>,
}

impl Loaded {
    pub fn load(ast: AstModule, definition: Definition) -> Result<Self> {
        let script = Script::load_with(ast, &GLOBALS)?;
        Ok(Self { definition, script })
    }

    pub fn configure(self: Arc<Self>, path: Option<&std::path::Path>) -> Result<Arc<Configured>> {
        let settings = settings::snapshot(&self.definition.settings, path)?;
        Ok(Arc::new(Configured {
            script: self,
            settings,
        }))
    }

    /// Runs a helper the extension may run, or notes it in a preview.
    async fn run(&self, input: &Invocation, run: Run) -> Result<rho_script::Ran> {
        let program = run.argv.first().context("missing program name")?;
        let allowed = self.definition.runs.contains(program);
        ensure!(allowed, "{program} is not in runs");
        let timeout = run.timeout.context("run needs a timeout")?;
        ensure!(
            timeout <= DEADLINE,
            "timeout must be at most {} s, got {}",
            DEADLINE.as_secs(),
            timeout.as_secs()
        );
        if let Some(preview) = &input.preview {
            let _ = preview.helper.set(run.argv);
            bail!("sample stopped before running a helper");
        }
        let command = &input.command;
        let (code, out) = run::run(run.argv, run.stdin, &command.cwd, &command.environment).await?;
        Ok(rho_script::Ran {
            code,
            out: input.secrets.filter_str(&out).into_owned(),
            err: None,
        })
    }

    fn write(&self, input: &Invocation, directory: &str, records: &str) -> Result<()> {
        let root = self.definition.log_root(&input.command.environment)?;
        for path in [root.to_string_lossy().as_ref(), directory] {
            ensure!(
                matches!(
                    input.secrets.filter_str(path),
                    std::borrow::Cow::Borrowed(_)
                ),
                "log path contains a session secret"
            );
        }
        log::append(&root, directory, records)
    }
}

/// The two callbacks of a command must see the same overrides, even across an edit.
pub(super) struct Configured {
    script: Arc<Loaded>,
    pub settings: settings::Snapshot,
}

#[derive(serde::Serialize)]
#[serde(tag = "action", content = "reason", rename_all = "snake_case")]
pub(super) enum Guard {
    Ask(String),
    Stop(String),
}

impl Guard {
    fn reason(&self) -> &str {
        match self {
            Self::Ask(reason) | Self::Stop(reason) => reason,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum GuardAnswer {
    Ask(Ask),
    Stop(Stop),
}

pub(super) enum Stage {
    Before,
    Guard,
    After(CommandResult),
}

impl Configured {
    pub fn invoke(
        &self,
        input: Arc<Invocation>,
        text: &str,
        changed: bool,
        stage: Stage,
        cancelled: &CancellationToken,
    ) -> Result<Reply> {
        let (name, expected) = match stage {
            Stage::After(_) => ("after_command", "note(text)"),
            Stage::Before => ("before_command", "change(text)"),
            Stage::Guard => ("guard_command", "ask(reason), stop(reason)"),
        };
        if !self.script.script.has(name) {
            return Ok(Reply::default());
        }
        let mut arguments = vec![self.command(&input, text, changed)?];
        let mut log = None;
        if let Stage::After(result) = stage {
            let id = uuid::Uuid::new_v4().to_string();
            arguments.push(Argument::Fields(vec![
                ("output_bytes", Argument::Data(json!(result.output_bytes))),
                ("failed", Argument::Data(json!(result.failed))),
                ("finished", Argument::Data(json!(result.finished))),
                ("id", Argument::Data(json!(id))),
            ]));
            log = Some(Arc::new(Log::new(input.secrets.clone())));
        }
        let (script, asked) = (self.script.clone(), input.clone());
        let runner = move |run| {
            let (script, input) = (script.clone(), asked.clone());
            async move { script.run(&input, run).await }.boxed()
        };
        let mut question = Question::new(name, arguments, Arc::new(runner));
        question.state = log.clone().map(|log| log as _);
        let answer = self.script.script.answer(question, cancelled.clone());
        ensure!(!cancelled.is_cancelled(), "extension cancelled");
        let answer = answer.map_err(|unanswered| match unanswered {
            Unanswered::Broken(error) => error,
            Unanswered::Said(..) | Unanswered::TimedOut => anyhow!("{unanswered:?}"),
        })?;
        let wrong = |_| anyhow!("{name} must return {expected} or None");
        let mut reply = Reply::default();
        let text = match name {
            "guard_command" => {
                let answer: Option<GuardAnswer> = serde_json::from_str(&answer).map_err(wrong)?;
                reply.guard = answer.map(|answer| match answer {
                    GuardAnswer::Ask(Ask { reason }) => Guard::Ask(reason),
                    GuardAnswer::Stop(Stop { reason }) => Guard::Stop(reason),
                });
                reply.guard.as_ref().map(Guard::reason)
            }
            "after_command" => {
                let answer: Option<Call<Note>> = serde_json::from_str(&answer).map_err(wrong)?;
                reply.text = answer.map(|Call(note)| note.text);
                reply.text.as_deref()
            }
            _ => {
                let answer: Option<Call<Change>> = serde_json::from_str(&answer).map_err(wrong)?;
                reply.text = answer.map(|Call(change)| change.text);
                reply.text.as_deref()
            }
        };
        ensure!(
            text.is_none_or(|text| !text.trim().is_empty() && !text.contains('\0')),
            "{name} returned empty text or text containing a NUL character"
        );
        // A valid note describes a command that already ran. A failed log
        // write must not suppress it or turn it into an invocation failure.
        if let Some((directory, records)) = log.as_ref().and_then(|log| log.asked()) {
            if let Some(preview) = &input.preview {
                ensure!(
                    !self.script.definition.writes.is_empty(),
                    "append_log needs a declared log directory"
                );
                log::validate_directory(directory)?;
                let _ = preview.log.set(directory.clone());
            } else {
                reply.log_error = self.script.write(&input, directory, records).err();
            }
        }
        Ok(reply)
    }

    /// `cmd`, as every callback gets it.
    fn command(&self, input: &Invocation, text: &str, changed: bool) -> Result<Argument> {
        let environment = &input.command.environment;
        let env: Map<String, Json> = match environment {
            ProcessEnvironment::Explicit { variables } => variables
                .iter()
                .map(|(key, value)| (key.to_owned(), json!(input.secrets.filter_str(value))))
                .collect(),
            _ => std::env::vars_os()
                .filter_map(|(key, _)| {
                    let key = key.into_string().ok()?;
                    let value = rho_tools::process_variable(environment, &key)?;
                    Some((key, json!(value.into_string().ok()?)))
                })
                .collect(),
        };
        let settings = self
            .settings
            .iter()
            .map(|(name, value)| Ok((name.clone(), serde_json::to_value(value)?)))
            .collect::<Result<Map<_, _>>>()?;
        let shell = if cfg!(windows) {
            Shell::Powershell
        } else {
            Shell::Bash
        };
        let cwd = input.command.cwd.to_string_lossy();
        Ok(Argument::Fields(vec![
            ("settings", Argument::Named(settings)),
            ("text", Argument::Data(json!(text))),
            ("shell", Argument::Data(json!(shell))),
            ("cwd", Argument::Data(json!(cwd))),
            ("env", Argument::Data(Json::Object(env))),
            ("changed", Argument::Data(json!(changed))),
        ]))
    }
}
