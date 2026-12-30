//! The sessions tool's projection of session command schemas.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::session::command::Action;

/// Adds the core's actions to the history `schema`, with each action's
/// arguments as the core's own schema has them, so the tool and `rho mcp
/// serve` take the same arguments. An argument several actions take names
/// each action's use in its description, as [`describe`] words it. The
/// core's schema carries its protocol docs, which a model does not need:
/// each argument keeps the first sentence of its own, and [`compact`] drops
/// the rest. `steer` is left out, though a call may still name it: `prompt`
/// does what it does, and starts a turn when none runs.
pub(in crate::tools) fn extend_schema(schema: &mut Value) {
    // Each argument's descriptions, by the actions that give them, in
    // action order.
    let mut uses: BTreeMap<String, Vec<(&'static str, String)>> = BTreeMap::new();
    for action in Action::ALL {
        if action == Action::Steer {
            continue;
        }
        let mut own = Value::Object(action.input_schema());
        let defs = own.get("$defs").cloned().unwrap_or(Value::Null);
        inline_refs(&mut own, &defs);
        let name = action.name();
        let names = &mut schema["properties"]["action"]["enum"];
        if let Some(names) = names
            .as_array_mut()
            .filter(|names| !names.contains(&json!(name)))
        {
            names.push(json!(name));
        }
        let Some(arguments) = own.get_mut("properties").and_then(Value::as_object_mut) else {
            continue;
        };
        for (key, mut argument) in std::mem::take(arguments) {
            // Taken in place, so the merged description keeps its slot.
            if let Some(Value::String(said)) = argument.get_mut("description") {
                let said = first_sentence(&std::mem::take(said));
                uses.entry(key.clone()).or_default().push((name, said));
            }
            let properties = &mut schema["properties"];
            if properties.get(&key).is_none() {
                compact(&mut argument);
                properties[&key] = argument;
            }
        }
    }
    for (key, pairs) in uses {
        let known = &mut schema["properties"][&key];
        known["description"] = json!(describe(known["description"].as_str(), &pairs));
    }
}

/// An argument's merged description: `before`, the history's own, then one
/// `For a, b: text` clause per distinct text in `uses` (action, text) pairs,
/// naming every action that gives that text, in first-use order.
fn describe(before: Option<&str>, uses: &[(&str, String)]) -> String {
    let mut clauses: Vec<(Vec<&str>, &str)> = Vec::new();
    for (action, text) in uses {
        match clauses.iter_mut().find(|(_, said)| said == text) {
            Some((actions, _)) => actions.push(action),
            None => clauses.push((vec![action], text)),
        }
    }
    clauses
        .into_iter()
        .map(|(actions, text)| format!("For {}: {text}", actions.join(", ")))
        .fold(
            before.unwrap_or_default().to_owned(),
            |so_far, clause| match so_far.as_str() {
                "" => clause,
                so_far if so_far.ends_with('.') => format!("{so_far} {clause}"),
                so_far => format!("{so_far}. {clause}"),
            },
        )
}

/// The first sentence of `text`, its whitespace collapsed.
fn first_sentence(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.find(". ") {
        Some(end) => text[..=end].to_owned(),
        None => text,
    }
}

/// The protocol's mark on an enum variant kept only so a client reads
/// values a newer daemon sends; no caller sends it.
const OTHER_VARIANT: &str = "x-rho-other";

/// Rewrites a core argument's inlined schema as a model reads it: a
/// nullable argument reads as its type (`null` means "absent", which
/// leaving the argument out says), an enum written as `oneOf` variants
/// reads as one flat `enum` without the [`OTHER_VARIANT`], and the docs
/// inside it go. Its own description stays in place for [`extend_schema`]
/// to write.
fn compact(argument: &mut Value) {
    let Value::Object(fields) = argument else {
        return;
    };
    if let Some(Value::Array(options)) = fields.remove("anyOf") {
        let mut present = options
            .into_iter()
            .filter(|option| option.get("type") != Some(&json!("null")));
        match (present.next(), present.next()) {
            (Some(Value::Object(only)), None) => {
                // The option's description is its type's rustdoc, not the
                // argument's.
                for (key, field) in only.into_iter().filter(|(key, _)| key != "description") {
                    fields.entry(key).or_insert(field);
                }
            }
            (first, second) => {
                let kept: Vec<Value> = first.into_iter().chain(second).chain(present).collect();
                fields.insert("anyOf".into(), Value::Array(kept));
            }
        }
    }
    if let Some(Value::Array(types)) = fields.get_mut("type") {
        types.retain(|kind| kind != "null");
        if let [only] = types.as_slice() {
            let only = only.clone();
            fields.insert("type".into(), only);
        }
    }
    if fields.get("default") == Some(&Value::Null) {
        fields.remove("default");
    }
    if let Some(flat) = fields.get("oneOf").and_then(flat_enum) {
        fields.remove("oneOf");
        fields.insert("type".into(), json!("string"));
        fields.insert("enum".into(), Value::Array(flat));
    }
    fields.retain(|key, _| key == "description" || !is_doc_keyword(key));
    strip_inner_docs(fields);
}

/// The values of `variants` when each is a string `const` or `enum`, the
/// [`OTHER_VARIANT`] left out; `None` when any is another shape.
fn flat_enum(variants: &Value) -> Option<Vec<Value>> {
    let mut values = Vec::new();
    for variant in variants.as_array()? {
        if variant.get("type") != Some(&json!("string")) {
            return None;
        }
        if variant.get(OTHER_VARIANT) == Some(&Value::Bool(true)) {
            continue;
        }
        match (variant.get("const"), variant.get("enum")) {
            (Some(value), None) => values.push(value.clone()),
            (None, Some(Value::Array(more))) => values.extend(more.iter().cloned()),
            _ => return None,
        }
    }
    Some(values)
}

/// Whether `key` documents a schema rather than constrains it.
fn is_doc_keyword(key: &str) -> bool {
    key == "description" || key == "format" || key.starts_with("x-")
}

/// Drops the [doc keywords](is_doc_keyword) of every schema inside
/// `schema`'s `fields`.
fn strip_inner_docs(fields: &mut Map<String, Value>) {
    for (key, field) in fields.iter_mut() {
        match (key.as_str(), field) {
            // Argument names, not keywords: each value is a schema.
            ("properties", Value::Object(properties)) => {
                properties.values_mut().for_each(strip_docs);
            }
            ("properties", _) => {}
            (_, field) => strip_docs(field),
        }
    }
}

/// Drops the [doc keywords](is_doc_keyword) of `schema` and every schema
/// inside it.
pub(super) fn strip_docs(schema: &mut Value) {
    match schema {
        Value::Object(fields) => {
            fields.retain(|key, _| !is_doc_keyword(key));
            strip_inner_docs(fields);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_docs),
        _ => {}
    }
}

/// Replaces each `{"$ref": "#/$defs/Name"}` in `value` with `Name` from
/// `defs`, so an argument's schema stands alone in the merged schema.
fn inline_refs(value: &mut Value, defs: &Value) {
    if let Some(name) = value
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|reference| reference.strip_prefix("#/$defs/"))
    {
        let mut resolved = defs[name].clone();
        inline_refs(&mut resolved, defs);
        if let (Some(value), Value::Object(resolved)) = (value.as_object_mut(), resolved) {
            value.remove("$ref");
            for (key, field) in resolved {
                value.entry(key).or_insert(field);
            }
        }
        return;
    }
    match value {
        Value::Object(fields) => {
            fields.remove("$defs");
            fields
                .values_mut()
                .for_each(|field| inline_refs(field, defs));
        }
        Value::Array(items) => items.iter_mut().for_each(|item| inline_refs(item, defs)),
        _ => {}
    }
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
