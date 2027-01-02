use rho_script::json::{from_json_text, to_json_text};
use serde_json::Value as JsonValue;
use starlark::environment::GlobalsBuilder;
use starlark::eval::Evaluator;
use starlark::starlark_module;
use starlark::values::Value;

use super::{check_heap, guest};

#[starlark_module]
fn json_members(builder: &mut GlobalsBuilder) {
    fn encode<'v>(
        #[starlark(require = pos)] x: Value<'v>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        let text = to_json_text(x, guest(eval)?.max_heap_bytes, /*filter*/ None)?;
        let encoded = eval.heap().alloc(text);
        check_heap(eval)?;
        Ok(encoded)
    }

    fn decode<'v>(
        #[starlark(require = pos)] x: &str,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        check_heap(eval)?;
        let decoded = from_json_text(x, eval.heap())?;
        check_heap(eval)?;
        Ok(decoded)
    }
}

/// Adds the `json` namespace.
pub(super) fn json_api(builder: &mut GlobalsBuilder) {
    builder.namespace("json", json_members);
}

/// `value` as a tool's arguments or the script's result.
pub(super) fn to_json(value: Value<'_>, max_bytes: usize) -> anyhow::Result<JsonValue> {
    Ok(serde_json::from_str(&to_json_text(
        value, max_bytes, /*filter*/ None,
    )?)?)
}
