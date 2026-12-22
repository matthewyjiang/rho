//! The protocol as one JSON Schema document (#1657): every method's params
//! and result, every notification's params, and every error code, at
//! [`PROTOCOL_VERSION`].
//!
//! `schema/protocol.json` in this crate is [`document_text`], committed so that
//! clients in other languages can generate types from it; a test fails when
//! it is stale. Regenerate it with:
//!
//! ```text
//! cargo run -p rho-protocol --example protocol_schema > crates/rho-protocol/schema/protocol.json
//! ```
//!
//! CI compares it with the last release's (`scripts/check_protocol_compat.py`):
//! a change a protocol minor does not allow fails unless the major rises, and
//! any other change needs the minor to rise. While the major is 0, CI also
//! compares each change with the commit before it, where any change to the
//! wire needs the minor to rise.

use schemars::{generate::SchemaSettings, JsonSchema, SchemaGenerator};
use serde::{ser::SerializeMap, Serialize, Serializer};
use serde_json::{json, Map, Value};

use crate::{
    error::ALL,
    methods::{self, Method, Notification, Visitor},
    PROTOCOL_VERSION,
};

/// The marker on the `Unknown` variant of an enum that reads every value it
/// does not know as `Unknown` (`#[serde(other)]`), so a protocol minor may
/// add values to it.
const OTHER: &str = "x-rho-other";

/// The protocol's JSON Schema (draft 2020-12). Wire types are under
/// `$defs`; `methods` and `notifications` name them by method name, and
/// `errors` by wire code. `x-rho-refused-methods` lists the methods a
/// connection whose hello was refused for its version may still make
/// ([`crate::RefusedConnection`]).
pub fn document() -> Value {
    generate(SchemaSettings::draft2020_12())
}

/// [`document`] as `schema/protocol.json` holds it: pretty JSON, each
/// object's members in name order, whatever order `serde_json` keeps them
/// in for this build, except `errors`, whose members follow their errors'
/// names rather than their codes. A new code is taken at random
/// ([`crate::ErrorCode`]), so in code order it would mostly land last, where
/// two pull requests that each add one touch the same lines.
pub fn document_text() -> String {
    let document = document();
    let mut text = serde_json::to_string_pretty(&Document(
        document.as_object().expect("the document is an object"),
    ))
    .expect("a JSON value always serializes");
    text.push('\n');
    text
}

/// The document's top level: its members as [`Sorted`] does, except
/// `errors`, as [`ErrorsByName`] does.
struct Document<'a>(&'a Map<String, Value>);

impl Serialize for Document<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut members: Vec<_> = self.0.iter().collect();
        members.sort_by_key(|(name, _)| *name);
        let mut map = serializer.serialize_map(Some(members.len()))?;
        for (name, value) in members {
            if name == "errors" {
                map.serialize_entry(name, &ErrorsByName(value))?;
            } else {
                map.serialize_entry(name, &Sorted(value))?;
            }
        }
        map.end()
    }
}

/// `value` as pretty JSON with a final newline, each object's members in name
/// order.
pub(crate) fn sorted_text(value: &Value) -> String {
    let mut text =
        serde_json::to_string_pretty(&Sorted(value)).expect("a JSON value always serializes");
    text.push('\n');
    text
}

/// A value with each object's members in name order, whatever order
/// `serde_json` keeps them in for this build: its `preserve_order` feature,
/// which another crate of the build may turn on, keeps insertion order.
/// [`crate::BuildId`] sorts its own canonical form the same way.
struct Sorted<'a>(&'a Value);

impl Serialize for Sorted<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Object(members) => {
                let mut members: Vec<_> = members.iter().collect();
                members.sort_by_key(|(name, _)| *name);
                let mut map = serializer.serialize_map(Some(members.len()))?;
                for (name, value) in members {
                    map.serialize_entry(name, &Sorted(value))?;
                }
                map.end()
            }
            Value::Array(items) => serializer.collect_seq(items.iter().map(Sorted)),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
                self.0.serialize(serializer)
            }
        }
    }
}

/// The `errors` object, its members in the order of their errors' names.
struct ErrorsByName<'a>(&'a Value);

impl Serialize for ErrorsByName<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let errors = self.0.as_object().expect("`errors` is an object");
        let mut errors: Vec<_> = errors.iter().collect();
        errors.sort_by_key(|(_, error)| error["name"].as_str());
        let mut map = serializer.serialize_map(Some(errors.len()))?;
        for (code, error) in errors {
            map.serialize_entry(code, &Sorted(error))?;
        }
        map.end()
    }
}

/// The document as `settings` describe the types. Their default contract is
/// what the daemon accepts; a test holds what it sends to the same shape.
fn generate(settings: SchemaSettings) -> Value {
    let mut publisher = Publisher {
        generator: settings.into_generator(),
        methods: Map::new(),
        notifications: Map::new(),
    };
    methods::visit(&mut publisher);
    let Publisher {
        mut generator,
        methods,
        notifications,
    } = publisher;
    let errors: Map<String, Value> = ALL
        .iter()
        .map(|&code| {
            let mut error = json!({ "name": code.name() });
            if let Some(data) = code.data_schema(&mut generator) {
                error["data"] = data.to_value();
            }
            (code.code().to_string(), error)
        })
        .collect();
    let mut definitions = generator.take_definitions(/*apply_transforms*/ true);
    definitions.values_mut().for_each(widen_other);
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "rho daemon protocol",
        "protocol": PROTOCOL_VERSION,
        "methods": methods,
        "notifications": notifications,
        "errors": errors,
        "x-rho-refused-methods": crate::server_route::REFUSED_METHODS,
        "$defs": definitions,
    })
}

/// Makes an enum's [`OTHER`] variant match what serde reads as it: any
/// string, or for an internally tagged enum any tag. Its variants then
/// overlap, so they become `anyOf`.
fn widen_other(schema: &mut Value) {
    let Some(variants) = schema.get_mut("oneOf").and_then(Value::as_array_mut) else {
        return;
    };
    let Some(other) = variants
        .iter_mut()
        .find(|variant| variant.get(OTHER).is_some())
    else {
        return;
    };
    let other = other
        .as_object_mut()
        .expect("a variant schema is an object");
    if other.remove("const").is_none() {
        let tag = other
            .get_mut("properties")
            .and_then(Value::as_object_mut)
            .and_then(|fields| {
                fields
                    .values_mut()
                    .find(|field| field.get("const").is_some())
            })
            .expect("an `Unknown` variant is a unit variant: a value or a tag");
        *tag = json!({ "type": "string" });
    }
    other.insert(
        "description".to_owned(),
        "Any other value: one a later protocol minor adds.".into(),
    );
    let schema = schema.as_object_mut().expect("an enum schema is an object");
    let variants = schema.remove("oneOf").expect("checked above");
    schema.insert("anyOf".to_owned(), variants);
}

/// Collects every method's and notification's schema; their types go to
/// the generator's definitions.
struct Publisher {
    generator: SchemaGenerator,
    methods: Map<String, Value>,
    notifications: Map<String, Value>,
}

impl Visitor for Publisher {
    fn method<M: Method, Params: JsonSchema, Wire: JsonSchema>(&mut self) {
        let schema = json!({
            "params": self.generator.subschema_for::<Params>().to_value(),
            "result": self.generator.subschema_for::<Wire>().to_value(),
        });
        self.methods.insert(M::NAME.to_owned(), schema);
    }

    fn notification<N: Notification, Wire: JsonSchema>(&mut self) {
        let schema = json!({ "params": self.generator.subschema_for::<Wire>().to_value() });
        self.notifications.insert(N::NAME.to_owned(), schema);
    }
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
