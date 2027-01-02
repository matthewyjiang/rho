use anyhow::{ensure, Context, Result};
use rho_protocol::{ExtensionSetting, ExtensionSettingValue as Value};
use rho_script::language::{Extension, Kind, OneOf};

/// The settings of an [`Extension`], for clients.
pub(in crate::extensions) fn declared(said: &Extension) -> Result<Vec<ExtensionSetting>> {
    let settings = said.settings.iter();
    settings
        .map(|(name, kind)| setting(name, kind).with_context(|| format!("setting {name:?}")))
        .collect()
}

fn setting(name: &str, kind: &Kind) -> Result<ExtensionSetting> {
    // Scripts read it as `cmd.settings.name`.
    ensure!(
        !name.is_empty()
            && !name.starts_with(|first: char| first.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
        "name must use only letters, digits and _, and cannot start with a digit"
    );
    let text = |default: &String| Value::String(default.clone());
    let (description, default, choices) = match kind {
        Kind::Boolean(it) => (&it.description, Value::Bool(it.default), &[][..]),
        Kind::Number(it) => (&it.description, Value::Int(it.default), &[][..]),
        Kind::Text(it) => (&it.description, text(&it.default), &[][..]),
        Kind::Choice(it) => {
            choice(it)?;
            (&it.description, text(&it.default), &it.values[..])
        }
    };
    Ok(ExtensionSetting::new(
        name.to_owned(),
        description.clone(),
        default,
        choices.to_vec(),
    ))
}

fn choice(it: &OneOf) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    ensure!(
        !it.values.is_empty() && it.values.iter().all(|value| seen.insert(value)),
        "choice() needs a non-empty list of distinct strings"
    );
    ensure!(
        it.values.contains(&it.default),
        "default {:?} must be one of {:?}",
        it.default,
        it.values
    );
    Ok(())
}
