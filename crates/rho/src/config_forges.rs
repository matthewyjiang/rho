//! `[forges]`: what serves each source control host the user configured,
//! by host. The daemon runs the program an entry names, so only the user's
//! own `config.toml` holds this table. `rho/config/table/*` edits it entry
//! by entry (`super::tables`).

use std::{
    borrow::Borrow,
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};

/// Each configured host's forge.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(transparent)]
pub(crate) struct ForgesConfig(BTreeMap<ForgeHost, ForgeConfig>);

impl ForgesConfig {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The entry of `host`, which is in lowercase.
    pub(crate) fn get(&self, host: &str) -> Option<&ForgeConfig> {
        self.0.get(host)
    }

    /// Every entry, by host.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &ForgeConfig)> {
        self.0.iter().map(|(host, forge)| (host.0.as_str(), forge))
    }
}

/// One `[forges."<host>"]` entry: the built-in `gh` forge, run as the
/// program `gh` names.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ForgeConfig {
    pub(crate) gh: ForgeProgram,
}

/// A forge's host as rho keeps every host: in lowercase, with no scheme,
/// user, port or path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct ForgeHost(String);

impl TryFrom<String> for ForgeHost {
    type Error = String;

    fn try_from(host: String) -> Result<Self, String> {
        let allowed = |byte: u8| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'-' | b'_')
        };
        // One that starts with `-` would read as an option of `gh`.
        let edges = |edge: char| matches!(edge, '.' | '-');
        if host.is_empty()
            || !host.bytes().all(allowed)
            || host.starts_with(edges)
            || host.ends_with(edges)
        {
            return Err(format!(
                "a forge is named by its host alone, in lowercase, such as \"ghe.corp.com\", with no scheme, port or path; got {host:?}"
            ));
        }
        Ok(Self(host))
    }
}

impl From<ForgeHost> for String {
    fn from(host: ForgeHost) -> Self {
        host.0
    }
}

impl Borrow<str> for ForgeHost {
    fn borrow(&self) -> &str {
        &self.0
    }
}

/// A program an entry names. Never a path relative to a working directory,
/// which a repository could then supply.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) enum ForgeProgram {
    /// An absolute path.
    At(PathBuf),
    /// `~/…`: this path from the user's home.
    InHome(PathBuf),
    /// A bare name to find on the login's `PATH`.
    Named(String),
}

impl TryFrom<String> for ForgeProgram {
    type Error = String;

    fn try_from(program: String) -> Result<Self, String> {
        let path = Path::new(&program);
        if path.is_absolute() {
            return Ok(Self::At(path.to_path_buf()));
        }
        let mut parts = path.components();
        match (parts.next(), parts.as_path()) {
            (Some(Component::Normal(home)), rest)
                if home == "~" && rest != Path::new("") =>
            {
                Ok(Self::InHome(rest.to_path_buf()))
            }
            (Some(Component::Normal(name)), rest)
                if name != "~" && name == path.as_os_str() && rest == Path::new("") =>
            {
                Ok(Self::Named(program))
            }
            _ => Err(format!(
                "a forge's program is an absolute path, one from the home (\"~/bin/gh\"), or a name on the PATH; got {program:?}"
            )),
        }
    }
}

impl From<ForgeProgram> for String {
    fn from(program: ForgeProgram) -> Self {
        match program {
            ForgeProgram::At(path) => path.to_string_lossy().into_owned(),
            ForgeProgram::InHome(rest) => format!("~/{}", rest.to_string_lossy()),
            ForgeProgram::Named(name) => name,
        }
    }
}

#[cfg(test)]
#[path = "config_forges_tests.rs"]
mod tests;
