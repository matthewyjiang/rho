//! The adapter format as one JSON Schema document.
//!
//! `schema/watch-adapter.json` in this crate is [`document_text`], committed
//! for people who write adapters; a test fails when it is stale. Regenerate
//! it with:
//!
//! ```text
//! cargo run -p rho-protocol --example watch_adapter_schema > crates/rho-protocol/schema/watch-adapter.json
//! ```

use schemars::{generate::SchemaSettings, transform::RecursiveTransform};
use serde_json::{json, Value};

use super::{DescribeRequest, Description, Failure, ListRequest, Listing};
use crate::{
    forge_adapter::{bound_u32, of},
    schema::sorted_text,
};

/// The format's JSON Schema (draft 2020-12). Under `$defs`, each verb has
/// what it reads and prints, such as `list_input` and `list_output`, and
/// `failure` is what any of them prints when it exits nonzero.
pub fn document() -> Value {
    let mut generator = SchemaSettings::draft2020_12()
        .with_transform(RecursiveTransform(bound_u32))
        .into_generator();
    let calls = [
        ("describe_input", of::<DescribeRequest>(&mut generator)),
        ("describe_output", of::<Description>(&mut generator)),
        ("list_input", of::<ListRequest>(&mut generator)),
        ("list_output", of::<Listing>(&mut generator)),
        ("failure", of::<Failure>(&mut generator)),
    ];
    let mut definitions = generator.take_definitions(/*apply_transforms*/ true);
    definitions.extend(calls.map(|(name, schema)| (name.to_owned(), schema)));
    json!({
        "$id": "watch-adapter.json",
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "rho watch adapter format",
        "$defs": definitions,
    })
}

/// [`document`] as `schema/watch-adapter.json` holds it: pretty JSON, each
/// object's members in name order.
pub fn document_text() -> String {
    sorted_text(&document())
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
