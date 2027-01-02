//! What a command extension's functions are asked, and the functions only
//! they have.
use super::{log, run, settings, Definition, Invocation};
use crate::session_secrets::SecretFilter;
use anyhow::{anyhow, bail, ensure, Context, Result};
use futures_util::FutureExt as _;
use rho_script::{json::to_json_text, Argument, AstModule, Question, Run, Script, Unanswered};
use rho_sdk::{CancellationToken, ProcessEnvironment};
use rho_tools::CommandResult;
use serde_json::{json, Map, Value as Json};
use starlark::{
    environment::{Globals, GlobalsBuilder},
    eval::Evaluator,
    starlark_module,
    values::{list::ListRef, none::NoneType, Value},
};
use std::{
    sync::{Arc, LazyLock, OnceLock},
    time::Duration,
};

// Same tripwire as the rewrite hook: RTK 1.1 took 29–42 ms per invocation.
pub(super) const DEADLINE: Duration = Duration::from_secs(2);
static GLOBALS: LazyLock<Globals> = LazyLock::new(|| rho_script::globals(api));

pub(super) struct Loaded {
    pub definition: Definition,
    pub script: Arc<Script>,
}

#[derive(Default)]
pub(super) struct Reply {
    pub text: Option<String>,
    pub guard: Option<Guard>,
    pub log_error: Option<anyhow::Error>,
}

/// What `after_command` asked to log. Nothing is written before it returned.
struct Log {
    secrets: SecretFilter,
    asked: OnceLock<(String, String)>,
}

#[starlark_module]
fn api(builder: &mut GlobalsBuilder) {
    fn change<'v>(text: &str, eval: &mut Evaluator<'v, '_, '_>) -> anyhow::Result<Value<'v>> {
        Ok(eval.heap().alloc(("change", text)))
    }
    fn ask<'v>(reason: &str, eval: &mut Evaluator<'v, '_, '_>) -> anyhow::Result<Value<'v>> {
        Ok(eval.heap().alloc(("ask", reason)))
    }
    fn stop<'v>(reason: &str, eval: &mut Evaluator<'v, '_, '_>) -> anyhow::Result<Value<'v>> {
        Ok(eval.heap().alloc(("stop", reason)))
    }
    fn note<'v>(text: &str, eval: &mut Evaluator<'v, '_, '_>) -> anyhow::Result<Value<'v>> {
        Ok(eval.heap().alloc(("note", text)))
    }
    fn append_log<'v>(
        directory: &str,
        records: Value<'v>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<NoneType> {
        let log: &Log = rho_script::state(eval).context("append_log needs after_command")?;
        let mut text = String::new();
        let limit = rho_script::EngineLimits::default().max_heap_bytes;
        for value in ListRef::from_value(records)
            .context("expected a list of log records")?
            .iter()
        {
            text.push_str(&to_json_text(
                value,
                limit.saturating_sub(text.len()),
                Some(&log.secrets),
            )?);
            text.push('\n');
        }
        let first = log.asked.set((directory.to_owned(), text)).is_ok();
        ensure!(first, "append_log takes all records in one call");
        Ok(NoneType)
    }
}

impl Loaded {
    pub fn load(ast: AstModule, definition: Definition) -> Result<Self> {
        let script = Arc::new(Script::load_with(ast, &GLOBALS)?);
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
        self.may_run(&run, DEADLINE)?;
        if let Some(preview) = &input.preview {
            let _ = preview.helper.set(run.argv);
            bail!("sample stopped before running a helper");
        }
        let command = &input.command;
        start(run, &command.cwd, &command.environment, &input.secrets).await
    }

    /// Whether the file may start this program, for at most `most`.
    pub fn may_run(&self, run: &Run, most: Duration) -> Result<()> {
        let program = run.argv.first().context("missing program name")?;
        let allowed = self.definition.runs.contains(program);
        ensure!(allowed, "{program} is not in runs");
        let timeout = run.timeout.context("run needs a timeout")?;
        ensure!(
            timeout <= most,
            "timeout must be at most {} s, got {}",
            most.as_secs(),
            timeout.as_secs()
        );
        Ok(())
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

/// Starts a program that [`Loaded::may_run`] let through.
pub(super) async fn start(
    run: Run,
    cwd: &std::path::Path,
    environment: &ProcessEnvironment,
    secrets: &SecretFilter,
) -> Result<rho_script::Ran> {
    let (code, out) = run::run(run.argv, run.stdin, cwd, environment).await?;
    Ok(rho_script::Ran {
        code,
        out: secrets.filter_str(&out).into_owned(),
        err: None,
    })
}

/// The settings as a script's functions read them.
pub(super) fn settings_fields(settings: &settings::Snapshot) -> Result<Map<String, Json>> {
    settings
        .iter()
        .map(|(name, value)| Ok((name.clone(), serde_json::to_value(value)?)))
        .collect()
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
            Stage::After(_) => ("after_command", "note"),
            Stage::Before => ("before_command", "change"),
            Stage::Guard => ("guard_command", "ask or stop"),
        };
        if !self.script.script.has(name) {
            return Ok(Reply::default());
        }
        let mut arguments = vec![Argument::Fields(self.command(&input, text, changed)?)];
        let mut log = None;
        if let Stage::After(result) = stage {
            arguments.push(Argument::Fields(Map::from_iter([
                ("output_bytes".to_owned(), json!(result.output_bytes)),
                ("failed".to_owned(), json!(result.failed)),
                ("finished".to_owned(), json!(result.finished)),
                ("id".to_owned(), json!(uuid::Uuid::new_v4().to_string())),
            ])));
            log = Some(Arc::new(Log {
                secrets: input.secrets.clone(),
                asked: OnceLock::new(),
            }));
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
            Unanswered::Said(_, why) => anyhow!(why),
            Unanswered::TimedOut => anyhow!("timed out"),
        })?;
        let answer: Option<(String, String)> = serde_json::from_str(&answer)
            .map_err(|_| anyhow!("{name} must return {expected}(text) or None"))?;
        let mut reply = Reply::default();
        if let Some((tag, text)) = answer {
            ensure!(
                !text.trim().is_empty() && !text.contains('\0'),
                "invalid {expected} text"
            );
            match (name, tag.as_str()) {
                ("guard_command", "ask") => reply.guard = Some(Guard::Ask(text)),
                ("guard_command", "stop") => reply.guard = Some(Guard::Stop(text)),
                (_, tag) if tag == expected => reply.text = Some(text),
                _ => bail!("{name} must return {expected}(text) or None"),
            }
        }
        // A valid note describes a command that already ran. A failed log
        // write must not suppress it or turn it into an invocation failure.
        if let Some((directory, records)) = log.as_ref().and_then(|log| log.asked.get()) {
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
    fn command(&self, input: &Invocation, text: &str, changed: bool) -> Result<Map<String, Json>> {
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
        let settings = settings_fields(&self.settings)?;
        let shell = if cfg!(windows) { "powershell" } else { "bash" };
        Ok(Map::from_iter([
            ("settings".to_owned(), Json::Object(settings)),
            ("text".to_owned(), json!(text)),
            ("shell".to_owned(), json!(shell)),
            ("cwd".to_owned(), json!(input.command.cwd.to_string_lossy())),
            ("env".to_owned(), Json::Object(env)),
            ("changed".to_owned(), json!(changed)),
        ]))
    }
}
