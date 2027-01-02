//! What a script's functions can call.
use std::cell::OnceCell;

use anyhow::{bail, ensure, Context, Result};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use rho_sdk::CancellationToken;
use starlark::{
    any::ProvidesStaticType,
    environment::GlobalsBuilder,
    eval::Evaluator,
    starlark_module,
    values::{dict::DictRef, list::UnpackList, none::NoneType, structs::AllocStruct, Value},
};

use crate::{
    json::{from_json_text, to_json_text},
    End, EngineLimits, Ran, Runner, Unanswered,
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
    pub(crate) cancelled: CancellationToken,
    /// Set once: a script can't go on after it.
    ended: OnceCell<Unanswered>,
}

impl Call {
    pub(crate) fn new(runner: Runner, cancelled: CancellationToken) -> Self {
        Self {
            runner,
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

fn ended(eval: &Evaluator<'_, '_, '_>, end: End, message: &str) -> Result<NoneType> {
    call(eval)?.end(Unanswered::Said(end, message.to_owned()))
}

#[starlark_module]
pub(crate) fn asked(builder: &mut GlobalsBuilder) {
    /// Read from the file's text ([`crate::declaration`]), so running it does
    /// nothing.
    fn extension<'v>(#[starlark(kwargs)] fields: DictRef<'v>) -> anyhow::Result<NoneType> {
        let _ = fields;
        Ok(NoneType)
    }

    fn run<'v>(
        #[starlark(require = pos)] argv: UnpackList<String>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        let call = call(eval)?;
        let ran = tokio::runtime::Handle::current().block_on(async {
            tokio::select! {
                biased;
                () = call.cancelled.cancelled() => bail!("the call was cancelled"),
                ran = (call.runner)(argv.items) => ran,
            }
        });
        let Ran { code, out, err } = match ran {
            Ok(ran) => ran,
            Err(error) => return call.end(Unanswered::Broken(error)),
        };
        let heap = eval.heap();
        Ok(heap.alloc(AllocStruct([
            ("code", heap.alloc(code)),
            ("out", heap.alloc(out)),
            ("err", heap.alloc(err)),
        ])))
    }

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
