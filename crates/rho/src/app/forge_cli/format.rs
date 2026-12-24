//! Holds an adapter's answer against the format's JSON Schema and names
//! every field that is wrong, where reading it stops at the first. It knows
//! the keywords that schema uses; reading the answer afterwards catches what
//! a schema can't say.

use regex::Regex;
use rho_protocol::forge_adapter::schema;
use serde_json::Value;

/// What is wrong or odd in an answer, each line naming its field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Findings {
    /// What rho refuses.
    pub(super) wrong: Vec<String>,
    /// What rho ignores, which is often a typo.
    pub(super) ignored: Vec<String>,
}

/// The format's schema.
pub(super) struct Format(Value);

impl Format {
    pub(super) fn new() -> Self {
        Self(schema::document())
    }

    /// Holds `answer` against the definition `name`, such as
    /// `summary_output`.
    pub(super) fn hold(&self, name: &str, answer: &Value) -> Findings {
        let mut findings = Findings::default();
        self.walk(&self.0["$defs"][name], answer, "", &mut findings);
        findings
    }

    fn resolve<'a>(&'a self, mut schema: &'a Value) -> &'a Value {
        while let Some(name) = schema["$ref"]
            .as_str()
            .and_then(|name| name.strip_prefix("#/$defs/"))
        {
            schema = &self.0["$defs"][name];
        }
        schema
    }

    fn walk(&self, schema: &Value, value: &Value, field: &str, findings: &mut Findings) {
        let schema = self.resolve(schema);
        if let Some(choices) = schema["anyOf"].as_array() {
            self.any_of(choices, value, field, findings);
            return;
        }
        let mut wrong = |why: String| findings.wrong.push(named(field, &why));
        let words = words(schema);
        if !words.is_empty() {
            if !words.contains(value) {
                let words: Vec<String> = words.iter().map(Value::to_string).collect();
                let one_of = if words.len() == 1 { "" } else { "one of " };
                wrong(format!(
                    "must be {one_of}{}, and is {}",
                    words.join(", "),
                    shown(value)
                ));
            }
            return;
        }
        let kinds = kinds(schema);
        if !kinds.is_empty() && !kinds.iter().any(|kind| is_kind(value, kind)) {
            let kinds: Vec<&str> = kinds.into_iter().filter(|kind| *kind != "null").collect();
            wrong(format!(
                "must be {}, and is {}",
                kinds
                    .iter()
                    .map(|kind| article(kind))
                    .collect::<Vec<_>>()
                    .join(" or "),
                shown(value)
            ));
            return;
        }
        match value {
            Value::String(text) => {
                let fits = schema["pattern"]
                    .as_str()
                    .and_then(|pattern| Regex::new(pattern).ok())
                    .is_none_or(|pattern| pattern.is_match(text));
                if !fits {
                    let meant = schema["description"].as_str().unwrap_or_default();
                    let meant = meant.split_whitespace().collect::<Vec<_>>().join(" ");
                    wrong(format!("{} isn't what goes here. {meant}", shown(value)));
                }
            }
            Value::Number(number) => {
                let number = number.as_f64();
                let out = |bound: &str, over: fn(&f64, &f64) -> bool| {
                    let bound = schema[bound].as_f64()?;
                    number.filter(|number| over(number, &bound)).map(|_| bound)
                };
                if let Some(least) = out("minimum", f64::lt) {
                    wrong(format!("must be at least {least}, and is {value}"));
                }
                if let Some(most) = out("maximum", f64::gt) {
                    wrong(format!("must be at most {most}, and is {value}"));
                }
            }
            Value::Array(items) => {
                for (at, item) in items.iter().enumerate() {
                    self.walk(&schema["items"], item, &format!("{field}[{at}]"), findings);
                }
            }
            Value::Object(fields) => {
                let inside = |name: &str| match field {
                    "" => name.to_owned(),
                    field => format!("{field}.{name}"),
                };
                for name in schema["required"].as_array().into_iter().flatten() {
                    let name = name.as_str().unwrap_or_default();
                    if !fields.contains_key(name) {
                        findings.wrong.push(named(&inside(name), "missing"));
                    }
                }
                let Some(known) = schema["properties"].as_object() else {
                    return;
                };
                for (name, value) in fields {
                    match known.get(name) {
                        Some(schema) => self.walk(schema, value, &inside(name), findings),
                        None => findings
                            .ignored
                            .push(named(&inside(name), "rho doesn't know this field")),
                    }
                }
            }
            Value::Null | Value::Bool(_) => {}
        }
    }

    /// A value that may be one of several things: absent or something, or a
    /// word rho knows or any later one.
    fn any_of(&self, choices: &[Value], value: &Value, field: &str, findings: &mut Findings) {
        let mut tried: Vec<(&Value, Findings)> = Vec::new();
        for choice in choices {
            let mut found = Findings::default();
            self.walk(choice, value, field, &mut found);
            tried.push((self.resolve(choice), found));
        }
        let fits = tried.iter().position(|(_, found)| found.wrong.is_empty());
        // What says why, when none fits: the choice that isn't `null`.
        let at = fits.or_else(|| {
            let absent = |schema: &Value| schema["type"] == "null";
            tried.iter().position(|(schema, _)| !absent(schema))
        });
        let later = fits.is_some_and(|fits| {
            let mut before = tried.iter().take(fits);
            value.is_string() && before.any(|(schema, _)| !words(schema).is_empty())
        });
        if let Some(at) = at {
            let (_, found) = tried.swap_remove(at);
            findings.wrong.extend(found.wrong);
            findings.ignored.extend(found.ignored);
        }
        if later {
            let why = format!("rho doesn't know {} and ignores it", shown(value));
            findings.ignored.push(named(field, &why));
        }
    }
}

fn named(field: &str, why: &str) -> String {
    match field {
        "" => format!("the answer {why}"),
        field => format!("`{field}`: {why}"),
    }
}

/// The values `schema` allows, when it lists them.
fn words(schema: &Value) -> Vec<Value> {
    if let Some(one) = schema.get("const") {
        return vec![one.clone()];
    }
    if let Some(some) = schema["enum"].as_array() {
        return some.clone();
    }
    let choices = schema["oneOf"].as_array();
    choices.into_iter().flatten().flat_map(words).collect()
}

/// The JSON types `schema` allows; none when it doesn't say.
fn kinds(schema: &Value) -> Vec<&str> {
    match &schema["type"] {
        Value::String(kind) => vec![kind],
        Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

fn is_kind(value: &Value, kind: &str) -> bool {
    match kind {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "integer" => value.is_i64() || value.is_u64(),
        "string" => value.is_string(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        _ => true,
    }
}

fn article(kind: &str) -> &str {
    match kind {
        "boolean" => "true or false",
        "integer" => "a whole number",
        "string" => "a string",
        "array" => "a list",
        "object" => "an object",
        kind => kind,
    }
}

/// `value`, or only what it is when it is long.
fn shown(value: &Value) -> String {
    /// About a line of a terminal.
    const SHOWN: usize = 60;
    match value {
        Value::Array(_) => "a list".to_owned(),
        Value::Object(_) => "an object".to_owned(),
        value => {
            let text = value.to_string();
            match text.char_indices().nth(SHOWN) {
                Some((cut, _)) => format!("{}…", &text[..cut]),
                None => text,
            }
        }
    }
}

#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;
