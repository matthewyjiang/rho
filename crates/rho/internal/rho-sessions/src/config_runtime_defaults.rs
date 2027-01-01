//! Defaults are kept by id even when the runtime isn't installed. Validate
//! against the current listing on a put, not when loading unrelated settings.
use rho_other_agents::{agent_runtime::AgentRuntime, runtime_choices::RuntimeChoices};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeDefaults {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<DefaultModel>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultModel {
    pub provider: String,
    pub model: String,
}

impl RuntimeDefaults {
    pub(super) fn check_edit(&self, key: &str, previous: Option<&Self>) -> Result<(), String> {
        let runtime: AgentRuntime = key
            .parse()
            .map_err(|_| format!(r#"unknown runtime "{key}""#))?;
        if !runtime.is_external_cli() {
            return Err("runtime defaults apply only to external runtimes".into());
        }
        let choices = RuntimeChoices::listed(runtime);
        let name = runtime.display_name();
        let previous_model = previous.and_then(|entry| entry.model.as_ref());
        if let Some(model) = &self.model {
            if previous_model != Some(model)
                && choices.offers_model(&model.provider, &model.model) != Some(true)
            {
                return Err(format!(
                    r#"model "{}/{}" is not offered by {name}"#,
                    model.provider, model.model
                ));
            }
        }
        for (id, value) in &self.options {
            if previous.and_then(|entry| entry.options.get(id)) == Some(value) {
                continue;
            }
            let Some(option) = choices.option(id) else {
                return Err(format!(r#"unknown option "{id}" for {name}"#));
            };
            if !option.values.iter().any(|v| v.value == *value) {
                return Err(format!(
                    r#"value "{value}" is not offered for {name} option "{id}""#
                ));
            }
        }
        Ok(())
    }
}
