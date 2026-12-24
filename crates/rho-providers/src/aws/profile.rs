//! The shared AWS `config` and `credentials` files.
//!
//! Only what the credential chain and region lookup read: sections, and
//! `key = value` pairs in them. Indented sub-property lines (an `s3 =` block)
//! are skipped, and comment lines start with `#` or `;`.

use std::collections::HashMap;

use super::AwsEnvironment;

type Section = HashMap<String, String>;

/// Parsed `config` and `credentials` files. A missing or unreadable file
/// reads as empty, the way the AWS CLI treats it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ProfileFiles {
    /// `config` sections by header: `default`, `profile NAME`, `sso-session NAME`.
    config: HashMap<String, Section>,
    /// `credentials` sections by profile name.
    credentials: HashMap<String, Section>,
}

/// One profile's keys, with `credentials` file values over `config` ones.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Profile {
    keys: Section,
}

impl Profile {
    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        self.keys
            .get(key)
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }
}

impl ProfileFiles {
    pub(crate) fn load(env: &AwsEnvironment) -> Self {
        let read = |path: Option<std::path::PathBuf>| {
            path.and_then(|path| std::fs::read_to_string(path).ok())
                .unwrap_or_default()
        };
        Self::parse(&read(env.config_file()), &read(env.credentials_file()))
    }

    pub(crate) fn parse(config: &str, credentials: &str) -> Self {
        Self {
            config: parse_sections(config),
            credentials: parse_sections(credentials),
        }
    }

    /// Profile `name`, or `None` when neither file has it.
    pub(crate) fn profile(&self, name: &str) -> Option<Profile> {
        let config_header = if name == "default" {
            "default".to_owned()
        } else {
            format!("profile {name}")
        };
        let from_config = self.config.get(&config_header);
        let from_credentials = self.credentials.get(name);
        if from_config.is_none() && from_credentials.is_none() {
            return None;
        }
        let mut keys = from_config.cloned().unwrap_or_default();
        keys.extend(from_credentials.cloned().unwrap_or_default());
        Some(Profile { keys })
    }

    /// The `[sso-session NAME]` section of `config`.
    pub(crate) fn sso_session(&self, name: &str) -> Option<Profile> {
        self.config
            .get(&format!("sso-session {name}"))
            .map(|keys| Profile { keys: keys.clone() })
    }
}

fn parse_sections(text: &str) -> HashMap<String, Section> {
    let mut sections: HashMap<String, Section> = HashMap::new();
    let mut current: Option<String> = None;
    for line in text.lines() {
        if line.starts_with([' ', '\t']) {
            continue;
        }
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(header) = line
            .strip_prefix('[')
            .and_then(|rest| rest.split_once(']'))
            .map(|(header, _)| header)
        {
            let header = header.split_whitespace().collect::<Vec<_>>().join(" ");
            sections.entry(header.clone()).or_default();
            current = Some(header);
            continue;
        }
        let (Some(section), Some((key, value))) = (current.as_ref(), line.split_once('=')) else {
            continue;
        };
        let value = strip_inline_comment(value.trim());
        if let Some(keys) = sections.get_mut(section) {
            keys.insert(key.trim().to_ascii_lowercase(), value.to_owned());
        }
    }
    sections
}

/// Drops a ` #` or ` ;` comment after a value. A `#` with no space before it
/// stays, since it may belong to the value.
fn strip_inline_comment(value: &str) -> &str {
    [" #", "\t#", " ;", "\t;"]
        .iter()
        .filter_map(|marker| value.find(marker))
        .min()
        .map_or(value, |index| value[..index].trim_end())
}

#[cfg(test)]
#[path = "profile_tests.rs"]
mod tests;
