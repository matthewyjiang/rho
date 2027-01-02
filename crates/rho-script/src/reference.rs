//! The reference of what a file can say, made of [`crate::language`].
//!
//! `reference/extensions.json` is [`json()`] and the page on the docs site is
//! [`page`]. Write both again after a change:
//!
//! ```text
//! cargo run -p rho-script --example extension_reference > crates/rho-script/reference/extensions.json
//! cargo run -p rho-script --example extension_reference page > docs/integrations/extension-reference.md
//! ```
use schemars::generate::SchemaSettings;
use serde::Serialize;
use serde_json::{Map, Value as Json};

use crate::{
    language::{Ask, Bar, Change, Extension, Note, Shell, Stop, CHOICES, THINGS},
    things::one_of,
};

/// The page's own words and examples, before the tables.
const INTRO: &str = include_str!("../reference/intro.md");

/// Everything a file can say, each with its comment.
#[derive(Serialize)]
pub struct Reference {
    /// `extension()` and the calls it can hold.
    pub extension: Vec<CallEntry>,
    /// The calls that the file's functions can make.
    pub functions: Vec<CallEntry>,
    pub choices: Vec<ChoiceEntry>,
}

#[derive(Serialize)]
pub struct CallEntry {
    pub name: String,
    pub doc: String,
    /// The ones it needs come first.
    pub fields: Vec<FieldEntry>,
}

#[derive(Serialize)]
pub struct FieldEntry {
    pub name: String,
    /// What it takes, in words.
    pub kind: String,
    pub doc: String,
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Json>,
}

#[derive(Serialize)]
pub struct ChoiceEntry {
    pub name: String,
    pub doc: String,
    pub values: Vec<ValueEntry>,
}

#[derive(Serialize)]
pub struct ValueEntry {
    /// As a file writes it: `Format.ANTHROPIC`.
    pub name: String,
    pub doc: String,
}

/// What a file can say now.
pub fn reference() -> Reference {
    let mut generator = SchemaSettings::draft2020_12().into_generator();
    generator.subschema_for::<Extension>();
    generator.subschema_for::<Change>();
    generator.subschema_for::<Ask>();
    generator.subschema_for::<Stop>();
    generator.subschema_for::<Note>();
    generator.subschema_for::<Bar>();
    generator.subschema_for::<Shell>();
    let schemas = generator.definitions();
    let choice = |name: &str| {
        let values = schemas[name]["oneOf"].as_array().into_iter().flatten();
        let values = values.map(|value| ValueEntry {
            name: text(&value["const"]),
            doc: text(&value["description"]),
        });
        ChoiceEntry {
            name: name.to_owned(),
            doc: text(&schemas[name]["description"]),
            values: values.collect(),
        }
    };
    Reference {
        extension: THINGS.iter().map(|it| call(&it.name, schemas)).collect(),
        functions: ["change", "ask", "stop", "note", "bar"]
            .map(|name| call(name, schemas))
            .into(),
        choices: CHOICES.iter().map(|it| choice(it.name)).collect(),
    }
}

fn call(name: &str, schemas: &Map<String, Json>) -> CallEntry {
    let schema = &schemas[name];
    let required = schema["required"].as_array();
    let fields = schema["properties"].as_object().into_iter().flatten();
    let fields = fields.map(|(field, schema)| FieldEntry {
        name: field.clone(),
        kind: kind(schema, schemas),
        doc: text(&schema["description"]),
        required: required.is_some_and(|all| all.iter().any(|it| it == field)),
        default: schema.get("default").cloned(),
    });
    let mut fields: Vec<_> = fields.collect();
    fields.sort_by_key(|field| !field.required);
    CallEntry {
        name: name.to_owned(),
        doc: text(&schema["description"]),
        fields,
    }
}

fn text(schema: &Json) -> String {
    let text = schema.as_str().expect("missing_docs asks for a sentence");
    text.to_owned()
}

/// What a field takes, in words.
fn kind(schema: &Json, schemas: &Map<String, Json>) -> String {
    if let Some(path) = schema["$ref"].as_str() {
        let name = path.rsplit('/').next().unwrap_or(path);
        let target = &schemas[name];
        return if name == "function" || CHOICES.iter().any(|it| it.name == name) {
            name.to_owned()
        } else if target["properties"].is_object() {
            format!("{name}()")
        } else {
            kind(target, schemas)
        };
    }
    if let Some(all) = schema["anyOf"].as_array().or(schema["oneOf"].as_array()) {
        let kinds = all.iter().filter(|it| it["type"] != "null");
        return one_of(&kinds.map(|it| kind(it, schemas)).collect::<Vec<_>>());
    }
    // One of several calls, as serde tags them.
    let call = schema["properties"].as_object();
    if let Some(call) = call.and_then(|it| it.values().next()) {
        return kind(call, schemas);
    }
    let kind_of = match &schema["type"] {
        Json::Array(all) => all.iter().find(|it| *it != "null"),
        one => Some(one),
    };
    match kind_of.and_then(Json::as_str) {
        Some("string") => "text".into(),
        Some("integer") => "whole number".into(),
        Some("number") => "number".into(),
        Some("boolean") => "True or False".into(),
        Some("object") if schema["additionalProperties"].is_object() => {
            format!(
                "names, each with {}",
                kind(&schema["additionalProperties"], schemas)
            )
        }
        Some("object") => "fields as JSON".into(),
        Some("array") => format!("list of {}", kind(&schema["items"], schemas)),
        _ => unreachable!("no words for {schema}"),
    }
}

/// [`reference`] as its file holds it.
pub fn json() -> String {
    format!("{:#}\n", serde_json::json!(reference()))
}

/// The page on the docs site.
pub fn page() -> String {
    let Reference {
        extension,
        functions,
        choices,
    } = reference();
    // A checkout on Windows gives the file CRLF.
    let intro = INTRO.replace("\r\n", "\n");
    // The site gives all tables in it the same columns.
    let mut page = format!("{intro}\n<div class=\"reference\">\n");
    for (title, calls) in [
        ("In `extension()`", extension),
        ("In your functions", functions),
    ] {
        page += &format!("\n## {title}\n");
        for CallEntry { name, doc, fields } in calls {
            page += &format!("\n### `{name}()`\n\n{doc}\n\n");
            page += "| Field | Takes | What it is |\n| --- | --- | --- |\n";
            for field in fields {
                let optional = if field.required { "" } else { ", optional" };
                let (name, kind, doc) = (field.name, linked(&field.kind), field.doc);
                let default = field.default.map(default).unwrap_or_default();
                page += &format!("| `{name}` | {kind}{optional} | {doc}{default} |\n");
            }
        }
    }
    page += "\n## Fixed choices\n";
    for ChoiceEntry { name, doc, values } in choices {
        page += &format!("\n### `{name}`\n\n{doc}\n\n| Value | Meaning |\n| --- | --- |\n");
        for ValueEntry { name, doc } in values {
            page += &format!("| `{name}` | {doc} |\n");
        }
    }
    page + "\n</div>\n"
}

/// `kind` with a link to each call and choice it names.
fn linked(kind: &str) -> String {
    let words = kind.split(' ').map(|word| {
        let name = word.trim_end_matches(',');
        if name.ends_with("()") || CHOICES.iter().any(|choice| choice.name == name) {
            let to = name.trim_end_matches("()").to_ascii_lowercase();
            word.replace(name, &format!("[`{name}`](#{to})"))
        } else {
            word.to_owned()
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

/// What a field is when left out, unless that is nothing.
fn default(value: Json) -> String {
    match value {
        Json::Bool(true) => " Default: `True`.".into(),
        Json::Bool(false) => " Default: `False`.".into(),
        Json::String(text) if !text.is_empty() => format!(" Default: `{text}`."),
        _ => String::new(),
    }
}

#[cfg(test)]
#[path = "reference_tests.rs"]
mod tests;
