//! What a script's functions can call.
use std::{
    any::Any,
    cell::OnceCell,
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::{bail, ensure, Context, Result};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use rho_sdk::{tool::ToolTextFilter, CancellationToken};
use serde_json::Map;
use starlark::{
    any::ProvidesStaticType,
    environment::GlobalsBuilder,
    eval::Evaluator,
    starlark_module,
    values::{
        list::{ListRef, UnpackList},
        none::{NoneOr, NoneType},
        structs::AllocStruct,
        Heap, Value,
    },
};

use crate::{
    json::{from_json_text, to_json_text},
    language::{Ask, Change, Note, Stop},
    things::Thing,
    End, EngineLimits, Ran, Run, Runner, Unanswered,
};

/// What an address's part keeps as it is (RFC 3986's unreserved characters).
const KEPT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[derive(ProvidesStaticType)]
pub(crate) struct Call {
    runner: Runner,
    state: Option<Arc<dyn Any + Send + Sync>>,
    /// What a program's arguments may hold together.
    max_argument_bytes: usize,
    pub(crate) cancelled: CancellationToken,
    /// Set once: a script can't go on after it.
    ended: OnceCell<Unanswered>,
}

impl Call {
    pub(crate) fn new(
        runner: Runner,
        state: Option<Arc<dyn Any + Send + Sync>>,
        limits: &EngineLimits,
        cancelled: CancellationToken,
    ) -> Self {
        Self {
            runner,
            state,
            max_argument_bytes: limits.max_heap_bytes,
            cancelled,
            ended: OnceCell::new(),
        }
    }

    pub(crate) fn into_ended(self) -> Option<Unanswered> {
        self.ended.into_inner()
    }

    fn end<T>(&self, ended: Unanswered) -> Result<T> {
        let _ = self.ended.set(ended);
        bail!("the call ended")
    }
}

fn call<'a>(eval: &'a Evaluator<'_, '_, '_>) -> Result<&'a Call> {
    eval.extra
        .and_then(|extra| extra.downcast_ref::<Call>())
        .context("only a function Rho calls can use this")
}

/// The [`Question::state`](crate::Question::state) of the call `eval` is in,
/// for a function of one kind of script.
pub fn state<'a, T: Any>(eval: &'a Evaluator<'_, '_, '_>) -> Option<&'a T> {
    call(eval).ok()?.state.as_ref()?.downcast_ref()
}

fn ended(eval: &Evaluator<'_, '_, '_>, end: End, message: &str) -> Result<NoneType> {
    call(eval)?.end(Unanswered::Said(end, message.to_owned()))
}

#[starlark_module]
pub(crate) fn shared(builder: &mut GlobalsBuilder) {
    fn run<'v>(
        argv: UnpackList<&'v str>,
        #[starlark(default = NoneOr::None)] timeout: NoneOr<i32>,
        #[starlark(default = NoneOr::None)] stdin: NoneOr<Value<'v>>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        let call = call(eval)?;
        // A list may name one long text many times.
        let bytes: usize = argv.items.iter().map(|arg| arg.len() + 1).sum();
        let limit = call.max_argument_bytes;
        ensure!(
            bytes <= limit,
            "the arguments have {bytes} bytes, over {limit}"
        );
        let timeout = timeout.into_option();
        ensure!(
            timeout.is_none_or(|timeout| timeout > 0),
            "timeout must be positive"
        );
        // Starlark's own error for a wrong type shows the value.
        let stdin = stdin.into_option().map(|stdin| {
            let text = stdin.unpack_str().context("stdin must be a string")?;
            anyhow::Ok(text.to_owned())
        });
        let run = Run {
            stdin: stdin.transpose()?,
            argv: argv.items.into_iter().map(str::to_owned).collect(),
            timeout: timeout.map(|seconds| Duration::from_secs(seconds.unsigned_abs().into())),
        };
        let ran = tokio::runtime::Handle::current().block_on(async {
            let program = run.argv.first().cloned().unwrap_or_default();
            let limit = run.timeout.unwrap_or(Duration::MAX);
            tokio::select! {
                biased;
                () = call.cancelled.cancelled() => bail!("the call was cancelled"),
                ran = tokio::time::timeout(limit, (call.runner)(run)) => ran
                    .unwrap_or_else(|_| bail!("{program} timed out after {} s", limit.as_secs())),
            }
        });
        let Ran { code, out, err } = match ran {
            Ok(ran) => ran,
            Err(error) => return call.end(Unanswered::Broken(error)),
        };
        let heap = eval.heap();
        let mut ran = vec![("code", heap.alloc(code)), ("out", heap.alloc(out))];
        ran.extend(err.map(|err| ("err", heap.alloc(err))));
        Ok(heap.alloc(AllocStruct(ran)))
    }
}

#[starlark_module]
pub(crate) fn asked(builder: &mut GlobalsBuilder) {
    /// `text` as one part of an address.
    fn quote(#[starlark(require = pos)] text: &str) -> anyhow::Result<String> {
        ensure!(
            !matches!(text, "" | "." | ".."),
            "{text:?} cannot be part of a URL path"
        );
        Ok(utf8_percent_encode(text, KEPT).to_string())
    }

    fn failed<'v>(
        #[starlark(require = pos)] message: &str,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<NoneType> {
        ended(eval, End::Failed, message)
    }

    fn signed_out<'v>(
        #[starlark(require = pos)] message: &str,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<NoneType> {
        ended(eval, End::SignedOut, message)
    }

    fn not_found<'v>(
        #[starlark(require = pos)] message: &str,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<NoneType> {
        ended(eval, End::NotFound, message)
    }
}

#[starlark_module]
fn json_members(builder: &mut GlobalsBuilder) {
    fn encode<'v>(#[starlark(require = pos)] value: Value<'v>) -> anyhow::Result<String> {
        to_json_text(
            value,
            EngineLimits::default().max_heap_bytes,
            /*filter*/ None,
        )
    }

    fn decode<'v>(
        #[starlark(require = pos)] text: &str,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        from_json_text(text, eval.heap())
    }
}

pub(crate) fn json_api(builder: &mut GlobalsBuilder) {
    builder.namespace("json", json_members);
}

/// What the functions of a provider's file can call.
#[starlark_module]
pub fn provider(builder: &mut GlobalsBuilder) {
    fn bar<'v>(#[starlark(kwargs)] fields: Value<'v>, heap: Heap<'v>) -> anyhow::Result<Value<'v>> {
        made::<crate::language::Bar>(fields, heap)
    }
}

/// What an `after_command` asked to log. It is only written once that
/// returned.
pub struct Log {
    filter: Box<dyn ToolTextFilter>,
    asked: OnceLock<(String, String)>,
}

impl Log {
    /// One whose records hold text only as `filter` leaves it.
    pub fn new(filter: impl ToolTextFilter + 'static) -> Self {
        Self {
            filter: Box::new(filter),
            asked: OnceLock::new(),
        }
    }

    /// The folder and the lines for it.
    pub fn asked(&self) -> Option<&(String, String)> {
        self.asked.get()
    }
}

/// What the functions of a command extension can call.
#[starlark_module]
pub fn command(builder: &mut GlobalsBuilder) {
    fn change<'v>(text: &str, heap: Heap<'v>) -> anyhow::Result<Value<'v>> {
        says::<Change>("text", text, heap)
    }

    fn ask<'v>(reason: &str, heap: Heap<'v>) -> anyhow::Result<Value<'v>> {
        says::<Ask>("reason", reason, heap)
    }

    fn stop<'v>(reason: &str, heap: Heap<'v>) -> anyhow::Result<Value<'v>> {
        says::<Stop>("reason", reason, heap)
    }

    fn note<'v>(text: &str, heap: Heap<'v>) -> anyhow::Result<Value<'v>> {
        says::<Note>("text", text, heap)
    }

    fn append_log<'v>(
        directory: &str,
        records: Value<'v>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<NoneType> {
        let log: &Log = state(eval).context("append_log needs after_command")?;
        let mut text = String::new();
        let limit = EngineLimits::default().max_heap_bytes;
        for value in ListRef::from_value(records)
            .context("expected a list of log records")?
            .iter()
        {
            text.push_str(&to_json_text(
                value,
                limit.saturating_sub(text.len()),
                Some(&*log.filter),
            )?);
            text.push('\n');
        }
        let first = log.asked.set((directory.to_owned(), text)).is_ok();
        ensure!(first, "append_log takes all records in one call");
        Ok(NoneType)
    }
}

/// A thing of one text.
fn says<'v, T: serde::de::DeserializeOwned + schemars::JsonSchema>(
    field: &str,
    text: &str,
    heap: Heap<'v>,
) -> anyhow::Result<Value<'v>> {
    let fields = Map::from_iter([(field.to_owned(), text.into())]);
    Ok(heap.alloc(Thing::of::<T>().call(fields)?))
}

/// A thing that a script makes, once its fields are right.
fn made<'v, T: serde::de::DeserializeOwned + schemars::JsonSchema>(
    fields: Value<'v>,
    heap: Heap<'v>,
) -> anyhow::Result<Value<'v>> {
    let most = EngineLimits::default().max_heap_bytes;
    let fields = serde_json::from_str(&to_json_text(fields, most, /*filter*/ None)?)?;
    Ok(heap.alloc(Thing::of::<T>().call(fields)?))
}
