use super::{log, run, settings, Deadline, Definition, Invocation};
use crate::{starlark_json::to_json_text, starlark_limits::EngineLimits};
use anyhow::{ensure, Context, Result};
use rho_sdk::ProcessEnvironment;
use rho_tools::CommandResult;
use starlark::{
    any::ProvidesStaticType,
    environment::{FrozenModule, Globals, GlobalsBuilder, Module},
    eval::Evaluator,
    starlark_module,
    syntax::AstModule,
    values::{
        dict::{AllocDict, DictRef},
        list::ListRef,
        none::NoneType,
        structs::AllocStruct,
        tuple::TupleRef,
        Value,
    },
};
use std::{
    cell::OnceCell,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

// Same tripwire as the rewrite hook: RTK 1.1 took 29–42 ms per invocation.
pub(super) const DEADLINE: Duration = Duration::from_secs(2);
static GLOBALS: LazyLock<Globals> = LazyLock::new(|| GlobalsBuilder::standard().with(api).build());

pub(super) struct Loaded {
    pub definition: Definition,
    module: FrozenModule,
}

#[derive(ProvidesStaticType)]
struct Call {
    input: Arc<Invocation>,
    script: Arc<Loaded>,
    deadline: Deadline,
    result: Option<CommandResult>,
    log: OnceCell<Log>,
}

#[derive(Default)]
pub(super) struct Reply {
    pub text: Option<String>,
    pub guard: Option<Guard>,
    pub log_error: Option<anyhow::Error>,
}

struct Log {
    directory: String,
    records: String,
}

impl Call {
    fn check(&self) -> Result<()> {
        ensure!(
            !self.input.command.cancellation.is_cancelled()
                && !self.deadline.cancelled.is_cancelled(),
            "extension cancelled"
        );
        ensure!(
            Instant::now() < self.deadline.until,
            "extension exceeded its {DEADLINE:?} deadline"
        );
        Ok(())
    }
}

fn guest<'a>(eval: &'a Evaluator<'_, '_, '_>) -> Result<&'a Call> {
    eval.extra
        .and_then(|v| v.downcast_ref::<Call>())
        .context("only a callback can use this function")
}

#[starlark_module]
fn api(builder: &mut GlobalsBuilder) {
    fn extension<'v>(
        #[starlark(kwargs)] fields: DictRef<'v>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<NoneType> {
        let _ = fields;
        ensure!(
            eval.extra.is_none(),
            "extension() must come first in the file"
        );
        Ok(NoneType)
    }
    fn setting<'v>(
        #[starlark(kwargs)] fields: DictRef<'v>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<NoneType> {
        let _ = fields;
        ensure!(eval.extra.is_none(), "setting() belongs inside extension()");
        Ok(NoneType)
    }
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
    fn run<'v>(
        argv: Value<'v>,
        timeout: i32,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        let call = guest(eval)?;
        call.check()?;
        let argv = ListRef::from_value(argv)
            .context("run needs an argument list")?
            .iter()
            .map(|arg| arg.unpack_str().context("expected a string argument"))
            .collect::<Result<Vec<_>>>()?;
        let bytes = argv.iter().map(|arg| arg.len() + 1).sum::<usize>();
        let limit = EngineLimits::default().max_heap_bytes;
        ensure!(
            bytes <= limit,
            "helper arguments exceed {limit} bytes: requested {bytes}"
        );
        let program = argv.first().context("missing program name")?;
        ensure!(
            call.script
                .definition
                .runs
                .iter()
                .any(|name| name == program),
            "{program} is not in runs"
        );
        ensure!(
            timeout > 0 && timeout as u64 <= DEADLINE.as_secs(),
            "timeout must be positive and at most {} s, got {timeout}",
            DEADLINE.as_secs()
        );
        if let Some(preview) = &call.input.preview {
            let _ = preview
                .helper
                .set(argv.into_iter().map(str::to_owned).collect());
            anyhow::bail!("sample stopped before running a helper");
        }
        let remaining = call
            .deadline
            .until
            .saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "extension deadline exceeded");
        let input = &call.input.command;
        let (code, out) = tokio::runtime::Handle::current().block_on(async {
            tokio::select! {
                biased;
                () = call.deadline.cancelled.cancelled() => anyhow::bail!("extension cancelled"),
                output = run::run(
                    argv.into_iter().map(str::to_owned).collect(),
                    &input.cwd,
                    &input.environment,
                    remaining.min(Duration::from_secs(timeout as u64)),
                    &input.cancellation,
                ) => output,
            }
        })?;
        let heap = eval.heap();
        Ok(heap.alloc(AllocStruct([
            ("code", heap.alloc(code)),
            (
                "out",
                heap.alloc(call.input.secrets.filter_str(&out).as_ref()),
            ),
        ])))
    }
    fn append_log<'v>(
        directory: &str,
        records: Value<'v>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<NoneType> {
        let call = guest(eval)?;
        ensure!(call.result.is_some(), "append_log needs after_command");
        let mut text = String::new();
        let limit = EngineLimits::default().max_heap_bytes;
        for value in ListRef::from_value(records)
            .context("expected a list of log records")?
            .iter()
        {
            text.push_str(&to_json_text(
                value,
                limit.saturating_sub(text.len()),
                Some(&call.input.secrets),
            )?);
            text.push('\n');
        }
        ensure!(
            call.log
                .set(Log {
                    directory: directory.to_owned(),
                    records: text
                })
                .is_ok(),
            "append_log takes all records in one call"
        );
        Ok(NoneType)
    }
}

impl Log {
    fn write(&self, call: &Call) -> Result<()> {
        let root = call
            .script
            .definition
            .log_root(&call.input.command.environment)?;
        for path in [root.to_string_lossy().as_ref(), &self.directory] {
            ensure!(
                matches!(
                    call.input.secrets.filter_str(path),
                    std::borrow::Cow::Borrowed(_)
                ),
                "log path contains a session secret"
            );
        }
        log::append(&root, &self.directory, &self.records)
    }
}

fn bound(eval: &mut Evaluator<'_, '_, '_>) -> Result<()> {
    let limits = EngineLimits::default();
    eval.set_max_tick_count(limits.max_ticks)?;
    eval.set_max_heap_size(limits.max_heap_bytes)?;
    eval.set_max_callstack_size(limits.max_callstack)?;
    Ok(())
}

impl Loaded {
    pub fn load(ast: AstModule, definition: Definition) -> Result<Self> {
        let module = Module::with_temp_heap(|module| -> Result<_> {
            let deadline = Instant::now() + DEADLINE;
            {
                let mut eval = Evaluator::new(&module);
                bound(&mut eval)?;
                eval.set_check_cancelled(Box::new(move || Instant::now() >= deadline));
                eval.eval_module(ast, &GLOBALS)
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
            }
            module.freeze().map_err(|e| anyhow::anyhow!("{e:?}"))
        })?;
        Ok(Self { definition, module })
    }

    pub fn configure(self: Arc<Self>, path: Option<&std::path::Path>) -> Result<Arc<Configured>> {
        let settings = settings::snapshot(&self.definition.settings, path)?;
        Ok(Arc::new(Configured {
            script: self,
            settings,
        }))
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
        deadline: Deadline,
    ) -> Result<Reply> {
        let (name, expected, result) = match stage {
            Stage::After(result) => ("after_command", "note", Some(result)),
            Stage::Before => ("before_command", "change", None),
            Stage::Guard => ("guard_command", "ask or stop", None),
        };
        let Some(function) = self.script.module.get_option(name)? else {
            return Ok(Reply::default());
        };
        let call = Call {
            input,
            script: self.script.clone(),
            deadline,
            result,
            log: OnceCell::new(),
        };
        call.check()?;
        let mut guard = None;
        let reply = Module::with_temp_heap(|module| -> Result<_> {
            let mut eval = Evaluator::new(&module);
            bound(&mut eval)?;
            eval.extra = Some(&call);
            eval.set_check_cancelled(Box::new(|| {
                call.input.command.cancellation.is_cancelled()
                    || call.deadline.cancelled.is_cancelled()
                    || Instant::now() >= call.deadline.until
            }));
            let h = module.heap();
            let env = &call.input.command.environment;
            let vars = match env {
                ProcessEnvironment::Explicit { variables } => {
                    h.alloc(AllocDict(variables.iter().map(|(key, value)| {
                        (key, h.alloc(call.input.secrets.filter_str(value).as_ref()))
                    })))
                }
                _ => h.alloc(AllocDict(std::env::vars_os().filter_map(|(k, _)| {
                    let key = k.into_string().ok()?;
                    let value = rho_tools::process_variable(env, &key)?.into_string().ok()?;
                    Some((key, value))
                }))),
            };
            use rho_protocol::ExtensionSettingValue as Setting;
            let settings = h.alloc(AllocDict(self.settings.iter().map(|(name, value)| {
                let value = match value {
                    Setting::Bool(b) => h.alloc(*b),
                    Setting::Int(i) => h.alloc(*i),
                    Setting::String(s) => h.alloc(s.as_str()),
                    _ => unreachable!("only locally declared settings reach command callbacks"),
                };
                (name.as_str(), value)
            })));
            let cmd = h.alloc(AllocStruct([
                ("settings", settings),
                ("text", h.alloc(text)),
                (
                    "shell",
                    h.alloc(if cfg!(windows) { "powershell" } else { "bash" }),
                ),
                (
                    "cwd",
                    h.alloc(call.input.command.cwd.to_string_lossy().as_ref()),
                ),
                ("env", vars),
                ("changed", h.alloc(changed)),
            ]));
            let mut args = vec![cmd];
            if let Some(r) = result {
                args.push(h.alloc(AllocStruct([
                    ("output_bytes", h.alloc(r.output_bytes as u64)),
                    ("failed", h.alloc(r.failed)),
                    ("finished", h.alloc(r.finished)),
                    ("id", h.alloc(uuid::Uuid::new_v4().to_string())),
                ])));
            }
            let value = eval
                .eval_function(h.access_owned_frozen_value(&function), &args, &[])
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let limit = EngineLimits::default().max_heap_bytes;
            let peak = h.peak_allocated_bytes();
            ensure!(
                peak <= limit,
                "extension heap exceeded {limit} bytes: used {peak}"
            );
            if value.is_none() {
                return Ok(None);
            }
            let tuple = TupleRef::from_value(value)
                .with_context(|| format!("{name} must return {expected}(text) or None"))?;
            let [tag, text] = tuple.content() else {
                anyhow::bail!("expected {expected}(text)")
            };
            let text = text.unpack_str().context("expected text")?;
            ensure!(
                !text.trim().is_empty() && !text.contains('\0'),
                "invalid {expected} text"
            );
            match (stage, tag.unpack_str()) {
                (Stage::Guard, Some("ask")) => guard = Some(Guard::Ask(text.to_owned())),
                (Stage::Guard, Some("stop")) => guard = Some(Guard::Stop(text.to_owned())),
                (Stage::Guard, _) => {
                    anyhow::bail!("guard_command must return None, ask(reason) or stop(reason)")
                }
                (_, Some(tag)) if tag == expected => return Ok(Some(text.to_owned())),
                _ => anyhow::bail!("expected {expected}(text)"),
            }
            Ok(None)
        })?;
        call.check()?;
        // A valid note describes a command that already ran. A failed log
        // write must not suppress it or turn it into an invocation failure.
        let log_error = match (call.log.get(), &call.input.preview) {
            (Some(log), Some(preview)) => {
                ensure!(
                    !call.script.definition.writes.is_empty(),
                    "append_log needs a declared log directory"
                );
                log::validate_directory(&log.directory)?;
                let _ = preview.log.set(log.directory.clone());
                None
            }
            (Some(log), None) => log.write(&call).err(),
            (None, _) => None,
        };
        Ok(Reply {
            text: reply,
            guard,
            log_error,
        })
    }
}
