//! What a declared tool takes, for the model and for its script.
use std::collections::BTreeSet;

use anyhow::{anyhow, bail, ensure, Context as _, Result};
use serde_json::{json, Map, Value as Json};

use crate::{
    language::{Input, Tool},
    things::one_of,
};

/// The longest name Anthropic's and OpenAI's APIs take.
const MAX_NAME_BYTES: usize = 64;

impl Tool {
    /// What the types can't say about a tool.
    pub fn check(&self) -> Result<()> {
        let name = &self.name;
        ensure!(
            // `__` is for the tools of MCP servers and OpenAPI sources.
            is_name(name) && !name.contains("__") && name.len() <= MAX_NAME_BYTES,
            "tool name {name:?}: use lowercase letters, digits and single _, starting with a letter, at most {MAX_NAME_BYTES} characters"
        );
        ensure!(
            !self.description.trim().is_empty(),
            "tool {name} needs a description"
        );
        for (argument, input) in &self.arguments {
            let check = || {
                ensure!(
                    is_name(argument),
                    "use lowercase letters, digits and _, starting with a letter"
                );
                if let Input::Choice(choice) = input {
                    ensure!(!choice.choices.is_empty(), "choice() needs a choice");
                }
                match input.default() {
                    Some(Json::Null) | None => Ok(()),
                    Some(default) => input.takes(&default).context("default"),
                }
            };
            check().map_err(|why| anyhow!("tool {name}, argument {argument}: {why:#}"))?;
        }
        Ok(())
    }

    /// The JSON schema of its arguments.
    pub fn schema(&self) -> Json {
        let properties: Map<_, _> = self
            .arguments
            .iter()
            .map(|(name, input)| (name.clone(), input.schema()))
            .collect();
        let required: Vec<_> = self
            .arguments
            .iter()
            .filter(|(_, input)| input.default().is_none())
            .map(|(name, _)| name)
            .collect();
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })
    }

    /// Every argument of a call, the ones left out as their default.
    pub fn arguments(&self, given: &Json) -> Result<Map<String, Json>> {
        let given = match given {
            Json::Null => &Map::new(),
            Json::Object(given) => given,
            _ => bail!("expected the arguments as an object"),
        };
        if let Some(unknown) = given
            .keys()
            .find(|name| !self.arguments.contains_key(*name))
        {
            let known: Vec<_> = self.arguments.keys().collect();
            bail!("unknown argument {unknown:?}; known: {}", one_of(&known));
        }
        let value = |(name, input): (&String, &Input)| {
            let value = match given.get(name) {
                Some(given) if !given.is_null() => {
                    input.takes(given).with_context(|| name.clone())?;
                    given.clone()
                }
                _ => input
                    .default()
                    .with_context(|| format!("missing argument {name}"))?,
            };
            anyhow::Ok((name.clone(), value))
        };
        self.arguments.iter().map(value).collect()
    }

    /// Checks all of `tools`, whose names must differ.
    pub fn check_all(tools: &[Self]) -> Result<()> {
        let mut names = BTreeSet::new();
        for tool in tools {
            tool.check()?;
            let first = names.insert(&tool.name);
            ensure!(first, "tool {} is there twice", tool.name);
        }
        Ok(())
    }
}

fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

impl Input {
    /// `None` if the model must give it.
    fn default(&self) -> Option<Json> {
        match self {
            Self::Text(text) => text.default.as_ref().map(|it| json!(it)),
            Self::Number(number) => number.default.map(|it| json!(it)),
            Self::Boolean(boolean) => boolean.default.map(|it| json!(it)),
            Self::Choice(choice) => choice.default.as_ref().map(|it| json!(it)),
        }
    }

    fn takes(&self, value: &Json) -> Result<()> {
        match self {
            Self::Text(_) => ensure!(value.is_string(), "expected text"),
            Self::Number(_) => ensure!(value.is_i64(), "expected a whole number"),
            Self::Boolean(_) => ensure!(value.is_boolean(), "expected true or false"),
            Self::Choice(choice) => {
                let known = value
                    .as_str()
                    .is_some_and(|value| choice.choices.iter().any(|choice| choice == value));
                ensure!(known, "expected {}", one_of(&choice.choices));
            }
        }
        Ok(())
    }

    fn schema(&self) -> Json {
        let (mut schema, description) = match self {
            Self::Text(text) => (json!({"type": "string"}), &text.description),
            Self::Number(number) => (json!({"type": "integer"}), &number.description),
            Self::Boolean(boolean) => (json!({"type": "boolean"}), &boolean.description),
            Self::Choice(choice) => (
                json!({"type": "string", "enum": choice.choices}),
                &choice.description,
            ),
        };
        schema["description"] = json!(description);
        if let Some(default) = self.default().filter(|default| !default.is_null()) {
            schema["default"] = default;
        }
        schema
    }
}

#[cfg(test)]
#[path = "tool_tests.rs"]
mod tests;
