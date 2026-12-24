//! How a setting's value reads to a person: one wording for `/config` and
//! for the commands that print settings.

use rho_protocol::{
    IntegerUnit, ModelChoice, ModelSelection, SettingKey, SettingKind, SettingSpec, SettingValue,
};

/// `value` of the setting `spec` describes, `None` being unset, which rho
/// chooses a value for when `automatic` names the setting. A model
/// among `models` reads as its label there, any other as
/// `provider/model`.
pub(crate) fn setting_value_text(
    spec: &SettingSpec,
    value: Option<&SettingValue>,
    automatic: &[SettingKey],
    models: &[ModelChoice],
) -> String {
    let Some(value) = value else {
        return match automatic.contains(&spec.key) {
            true => "Automatic",
            false => "not set",
        }
        .into();
    };
    match (&spec.kind, value) {
        (SettingKind::Bool, SettingValue::Bool(on)) => if *on { "on" } else { "off" }.into(),
        (SettingKind::Choice { choices }, SettingValue::Text(text)) => choices
            .iter()
            .find(|choice| &choice.value == text)
            .map_or_else(|| text.clone(), |choice| choice.label.clone()),
        (SettingKind::Integer { unit, .. }, SettingValue::Integer(number)) => match unit {
            Some(IntegerUnit::Percent) => format!("{number}%"),
            Some(IntegerUnit::Seconds) => format!("{number}s"),
            Some(IntegerUnit::Lines) => format!("{number} lines"),
            Some(IntegerUnit::Bytes) => format!("{number} bytes"),
            // `Unknown`, or a unit a newer daemon sends.
            _ => number.to_string(),
        },
        (_, SettingValue::Model(ModelSelection::Rho { provider, model })) => models
            .iter()
            .find(|choice| &choice.model.provider == provider && &choice.model.model == model)
            .map_or_else(
                || format!("{provider}/{model}"),
                |choice| choice.label.clone(),
            ),
        (_, SettingValue::Model(ModelSelection::ClaudeCli { model })) => {
            format!("claude-code/{}", model.as_deref().unwrap_or("default"))
        }
        (_, SettingValue::Text(text)) => text.clone(),
        (_, SettingValue::Integer(number)) => number.to_string(),
        (_, SettingValue::Bool(on)) => on.to_string(),
    }
}
