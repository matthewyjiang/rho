//! The adapter format as one JSON Schema document.
//!
//! `schema/forge-adapter.json` in this crate is [`document_text`], committed
//! for people who write adapters; a test fails when it is stale. Regenerate
//! it with:
//!
//! ```text
//! cargo run -p rho-protocol --example forge_adapter_schema > crates/rho-protocol/schema/forge-adapter.json
//! ```

use schemars::{
    generate::SchemaSettings, transform::RecursiveTransform, JsonSchema, Schema, SchemaGenerator,
};
use serde_json::{json, Map, Value};

use super::{
    ActRequest, Acted, BranchRequest, CommitRequest, Description, Detail, Failure, HostRequest,
    PullRequestRequest, ResolveRequest, Resolved, Status, Summary,
};
use crate::schema::sorted_text;

/// The format's JSON Schema (draft 2020-12). Under `$defs`, each verb has
/// what it reads and prints, such as `summary_input` and `summary_output`,
/// and `failure` is what any of them prints when it exits nonzero.
pub fn document() -> Value {
    let mut generator = SchemaSettings::draft2020_12()
        .with_transform(RecursiveTransform(bound_u32))
        .into_generator();
    let mut calls = Map::new();
    let mut call = |name: &str, schema: Value| calls.insert(name.to_owned(), schema);
    call("describe_input", of::<HostRequest>(&mut generator));
    call("describe_output", of::<Description>(&mut generator));
    call("branch_input", of::<BranchRequest>(&mut generator));
    call("branch_output", of::<Option<Summary>>(&mut generator));
    call("summary_input", of::<PullRequestRequest>(&mut generator));
    call("summary_output", of::<Summary>(&mut generator));
    call("detail_input", of::<PullRequestRequest>(&mut generator));
    call("detail_output", of::<Detail>(&mut generator));
    call("status_input", of::<HostRequest>(&mut generator));
    call("status_output", of::<Status>(&mut generator));
    call("resolve_input", of::<ResolveRequest>(&mut generator));
    call("resolve_output", of::<Option<Resolved>>(&mut generator));
    call("commit_input", of::<CommitRequest>(&mut generator));
    call("commit_output", of::<Option<Summary>>(&mut generator));
    call("act_input", of::<ActRequest>(&mut generator));
    call("act_output", of::<Acted>(&mut generator));
    call("failure", of::<Failure>(&mut generator));

    let mut definitions = generator.take_definitions(/*apply_transforms*/ true);
    definitions.extend(calls);
    json!({
        // Validators such as ajv find a schema another one names by this.
        "$id": "forge-adapter.json",
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "rho forge adapter format",
        "$defs": definitions,
    })
}

/// [`document`] as `schema/forge-adapter.json` holds it: pretty JSON, each
/// object's members in name order.
pub fn document_text() -> String {
    sorted_text(&document())
}

/// Says a `u32`'s largest value, in place of the `uint32` format schemars
/// gives it, which validators don't know.
fn bound_u32(schema: &mut Schema) {
    if schema.get("format").and_then(Value::as_str) == Some("uint32") {
        schema.remove("format");
        schema.insert("maximum".to_owned(), u32::MAX.into());
    }
}

fn of<T: JsonSchema>(generator: &mut SchemaGenerator) -> Value {
    generator.subschema_for::<T>().to_value()
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
