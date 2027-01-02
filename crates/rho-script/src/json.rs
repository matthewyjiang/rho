//! JSON in and out of a script, within the script's limits.
//!
//! Starlark's own `json` extension and `Value::to_json_value` have none, and
//! their stack use grows with the square of the nesting: 126 lists in each
//! other overflow a 2 MiB thread, which ends the whole process. The limit here
//! is on the text. A value parsed from 8 MiB of it can take 0.6 GB for a moment.

use std::io::{self, Write};

use starlark::values::dict::DictRef;
use starlark::values::list::ListRef;
use starlark::values::tuple::TupleRef;
use starlark::values::{Heap, Value};

/// `text` as a script's own value.
pub fn from_json_text<'v>(text: &str, heap: Heap<'v>) -> anyhow::Result<Value<'v>> {
    let value: serde_json::Value = serde_json::from_str(text)?;
    if has_too_large_number(&value) {
        anyhow::bail!("the JSON has a number too large for a float");
    }
    Ok(heap.alloc(value))
}

/// Whether a number is too large for a float. Starlark's conversion panics on
/// one such as `1e999`, and takes quadratic time for an integer.
fn has_too_large_number(value: &serde_json::Value) -> bool {
    use serde_json::Value as Json;
    match value {
        Json::Number(number) => number.as_f64().is_none(),
        Json::Array(items) => items.iter().any(has_too_large_number),
        Json::Object(fields) => fields.values().any(has_too_large_number),
        Json::Null | Json::Bool(_) | Json::String(_) => false,
    }
}

/// The deepest nesting `serde_json` parses, so that a script can decode what
/// it encodes.
const MAX_DEPTH: usize = 127;

pub fn to_json_text(
    value: Value<'_>,
    max_bytes: usize,
    filter: Option<&dyn rho_sdk::tool::ToolTextFilter>,
) -> anyhow::Result<String> {
    let mut text = CappedText {
        bytes: Vec::new(),
        max_bytes,
        filter,
    };
    write_json(value, /*depth*/ 0, &mut text)?;
    Ok(String::from_utf8(text.bytes)?)
}

/// Writes `value`, which `depth` lists, tuples and dictionaries hold.
fn write_json(value: Value<'_>, depth: usize, text: &mut CappedText<'_>) -> anyhow::Result<()> {
    if let Some(string) = value.unpack_str() {
        return text.string(string);
    }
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
                "string" => text.string(key.unpack_str().expect("string key"))?,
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

struct CappedText<'a> {
    filter: Option<&'a dyn rho_sdk::tool::ToolTextFilter>,
    bytes: Vec<u8>,
    max_bytes: usize,
}

impl CappedText<'_> {
    fn string(&mut self, value: &str) -> anyhow::Result<()> {
        let filtered = self.filter.map(|filter| filter.filter(value));
        serde_json::to_writer(self, filtered.as_deref().unwrap_or(value))?;
        Ok(())
    }
}

impl io::Write for CappedText<'_> {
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
