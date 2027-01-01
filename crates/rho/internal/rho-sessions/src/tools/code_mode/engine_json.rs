use crate::starlark_json::to_json_text;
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
        let value: JsonValue = serde_json::from_str(x)?;
        if has_too_large_number(&value) {
            anyhow::bail!("the JSON has a number too large for a float");
        }
        let decoded = eval.heap().alloc(value);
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

/// Whether a number is too large for a float. Starlark's conversion panics on
/// one such as `1e999`, and takes quadratic time for an integer.
fn has_too_large_number(value: &JsonValue) -> bool {
    match value {
        JsonValue::Number(number) => number.as_f64().is_none(),
        JsonValue::Array(items) => items.iter().any(has_too_large_number),
        JsonValue::Object(fields) => fields.values().any(has_too_large_number),
        JsonValue::Null | JsonValue::Bool(_) | JsonValue::String(_) => false,
    }
}
