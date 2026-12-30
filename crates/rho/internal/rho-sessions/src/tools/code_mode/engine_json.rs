//! JSON in and out of a script, within the script's limits.
//!
//! Starlark's own `json` extension and `Value::to_json_value` have none, and
//! their stack use grows with the square of the nesting: 126 lists in each
//! other overflow a 2 MiB thread, which ends the whole process. The limit here
//! is on the text. A value parsed from 8 MiB of it can take 0.6 GB for a moment.

use std::io::{self, Write};

use serde_json::Value as JsonValue;
use starlark::environment::GlobalsBuilder;
use starlark::eval::Evaluator;
use starlark::starlark_module;
use starlark::values::dict::DictRef;
use starlark::values::list::ListRef;
use starlark::values::tuple::TupleRef;
use starlark::values::Value;

use super::{check_heap, guest};

/// The deepest nesting `serde_json` parses, so that a script can decode what
/// it encodes.
const MAX_DEPTH: usize = 127;

#[starlark_module]
fn json_members(builder: &mut GlobalsBuilder) {
    fn encode<'v>(
        #[starlark(require = pos)] x: Value<'v>,
        eval: &mut Evaluator<'v, '_, '_>,
    ) -> anyhow::Result<Value<'v>> {
        let text = to_json_text(x, guest(eval)?.max_heap_bytes)?;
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
    Ok(serde_json::from_str(&to_json_text(value, max_bytes)?)?)
}

fn to_json_text(value: Value<'_>, max_bytes: usize) -> anyhow::Result<String> {
    let mut text = CappedText {
        bytes: Vec::new(),
        max_bytes,
    };
    write_json(value, /*depth*/ 0, &mut text)?;
    Ok(String::from_utf8(text.bytes)?)
}

/// Writes `value`, which `depth` lists, tuples and dictionaries hold.
fn write_json(value: Value<'_>, depth: usize, text: &mut CappedText) -> anyhow::Result<()> {
    let items = ListRef::from_value(value)
        .map(|list| list.content())
        .or_else(|| TupleRef::from_value(value).map(|tuple| tuple.content()));
    let fields = DictRef::from_value(value);
    if items.is_none() && fields.is_none() {
        // Nothing here holds another value, so starlark's own way is safe.
        return Ok(serde_json::to_writer(text, &value)?);
    }
    if depth == MAX_DEPTH {
        anyhow::bail!("JSON is nested deeper than {MAX_DEPTH} levels, or holds itself");
    }
    if let Some(items) = items {
        text.write_all(b"[")?;
        for (index, item) in items.iter().enumerate() {
            if index > 0 {
                text.write_all(b",")?;
            }
            write_json(*item, depth + 1, text)?;
        }
        text.write_all(b"]")?;
    }
    if let Some(fields) = fields {
        text.write_all(b"{")?;
        for (index, (key, field)) in fields.iter().enumerate() {
            if index > 0 {
                text.write_all(b",")?;
            }
            match key.get_type() {
                "string" => serde_json::to_writer(&mut *text, &key)?,
                "int" | "float" | "bool" => match key.to_json()?.as_str() {
                    "null" => anyhow::bail!("a JSON object can't have the key {key}"),
                    name => write!(text, "\"{name}\"")?,
                },
                other => anyhow::bail!("a JSON object can't have a key of type {other}"),
            }
            text.write_all(b":")?;
            write_json(field, depth + 1, text)?;
        }
        text.write_all(b"}")?;
    }
    Ok(())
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

struct CappedText {
    bytes: Vec<u8>,
    max_bytes: usize,
}

impl io::Write for CappedText {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.bytes.len() + bytes.len() > self.max_bytes {
            return Err(io::Error::other(format!(
                "JSON is larger than the script's heap limit of {} bytes",
                self.max_bytes
            )));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
