//! `[forges]`: what serves each source control host the user configured,
//! by host. The daemon runs the program an entry names, so only the user's
//! own `config.toml` holds this table. `rho/config/table/*` edits it entry
//! by entry (`super::tables`).

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::executable::{find_on, is_executable_file};

/// Each configured host's forge.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(
    try_from = "BTreeMap<ForgeHost, ForgeConfig>",
    into = "BTreeMap<ForgeHost, ForgeConfig>"
)]
pub(crate) struct ForgesConfig(BTreeMap<ForgeHost, ForgeConfig>);

impl TryFrom<BTreeMap<ForgeHost, ForgeConfig>> for ForgesConfig {
    type Error = String;

    fn try_from(forges: BTreeMap<ForgeHost, ForgeConfig>) -> Result<Self, String> {
        for (host, forge) in &forges {
            forge.may_serve(host)?;
        }
        Ok(Self(forges))
    }
}

impl From<ForgesConfig> for BTreeMap<ForgeHost, ForgeConfig> {
    fn from(forges: ForgesConfig) -> Self {
        forges.0
    }
}

impl ForgesConfig {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Every entry, by host.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &ForgeConfig)> {
        self.0.iter().map(|(host, forge)| (host.0.as_str(), forge))
    }
}

/// One `[forges."<host>"]` entry.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "ForgeEntry", into = "ForgeEntry")]
pub(crate) enum ForgeConfig {
    /// The built-in `gh` forge, run as this program.
    Gh(ForgeProgram),
    /// An adapter: a program that connects another forge.
    Adapter(AdapterConfig),
}

/// How to run an adapter. rho adds the verb as the last argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AdapterConfig {
    pub(crate) program: ForgeProgram,
    pub(crate) args: Vec<String>,
    /// The variables it gets besides the base set, by the name it sees:
    /// each one's name in the login environment, as for an MCP server.
    pub(crate) env_from_env: BTreeMap<String, String>,
}

/// A [`ForgeConfig`] as `config.toml` holds it.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ForgeEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gh: Option<ForgeProgram>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    env_from_env: BTreeMap<String, String>,
}

impl ForgeConfig {
    /// Refuses an adapter for github.com, which rho serves itself.
    pub(crate) fn may_serve(&self, host: &ForgeHost) -> Result<(), String> {
        match self {
            Self::Adapter(_) if host.0 == "github.com" => Err(
                "rho reads github.com itself, so its entry takes `gh` and no `command`".to_owned(),
            ),
            Self::Adapter(_) | Self::Gh(_) => Ok(()),
        }
    }
}

impl AdapterConfig {
    /// `command`, the program and its arguments, given `env_from_env`.
    pub(crate) fn new(
        command: Vec<String>,
        env_from_env: BTreeMap<String, String>,
    ) -> Result<Self, String> {
        let mut words = command.into_iter();
        let program = words
            .next()
            .ok_or("`command` names no program; give it as the first of the list")?;
        crate::tools::mcp::validate_stdio_environment(&BTreeMap::new(), &env_from_env, &[])
            .map_err(|error| error.to_string())?;
        Ok(Self {
            program: ForgeProgram::try_from(program)?,
            args: words.collect(),
            env_from_env,
        })
    }
}

impl TryFrom<ForgeEntry> for ForgeConfig {
    type Error = String;

    fn try_from(entry: ForgeEntry) -> Result<Self, String> {
        match entry {
            ForgeEntry {
                gh: Some(gh),
                command: None,
                env_from_env,
            } if env_from_env.is_empty() => Ok(Self::Gh(gh)),
            ForgeEntry {
                gh: Some(_),
                command: None,
                ..
            } => Err("`env_from_env` goes with `command`; `gh` gets the login environment".into()),
            ForgeEntry {
                gh: None,
                command: Some(command),
                env_from_env,
            } => AdapterConfig::new(command, env_from_env).map(Self::Adapter),
            ForgeEntry { .. } => {
                Err("a forge has either `gh` or `command`, and not both".to_owned())
            }
        }
    }
}

impl From<ForgeConfig> for ForgeEntry {
    fn from(forge: ForgeConfig) -> Self {
        match forge {
            ForgeConfig::Gh(gh) => Self {
                gh: Some(gh),
                command: None,
                env_from_env: BTreeMap::new(),
            },
            ForgeConfig::Adapter(AdapterConfig {
                program,
                args,
                env_from_env,
            }) => Self {
                gh: None,
                command: Some(std::iter::once(program.into()).chain(args).collect()),
                env_from_env,
            },
        }
    }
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
            return Err(
                "a forge is named by its host alone, in lowercase, such as \"ghe.corp.com\", with no scheme, port or path"
                    .to_owned(),
            );
        }
        Ok(Self(host))
    }
}

impl From<ForgeHost> for String {
    fn from(host: ForgeHost) -> Self {
        host.0
    }
}

impl std::fmt::Display for ForgeProgram {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&String::from(self.clone()))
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
    /// A bare name, found where a terminal finds it. It holds only what
    /// [`is_plain_name`] allows, so a login shell reads it as one word.
    Named(String),
}

impl ForgeProgram {
    /// The `gh` a terminal runs, which the built-in forge does.
    pub(crate) fn gh() -> Self {
        Self::Named("gh".to_owned())
    }

    /// The executable file this names, for a user whose home is `home`
    /// and whose `PATH` is `path`, if there is one.
    pub(crate) fn locate(&self, home: &Path, path: Option<&OsStr>) -> Option<PathBuf> {
        match self {
            Self::At(at) => Some(at.clone()).filter(|at| is_executable_file(at)),
            Self::InHome(rest) => Some(home.join(rest)).filter(|at| is_executable_file(at)),
            Self::Named(name) => find_on(name, path),
        }
    }
}

/// Whether `name` is a word no shell expands or reads as an option.
fn is_plain_name(name: &str) -> bool {
    let plain =
        |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'+');
    name.bytes().all(plain) && !name.starts_with(['-', '.'])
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
            (Some(Component::Normal(name)), _)
                if name == path.as_os_str() && is_plain_name(&program) =>
            {
                Ok(Self::Named(program))
            }
            _ => Err(
                "a forge's program is an absolute path, one from the home (\"~/bin/gh\"), or a name on the PATH"
                    .to_owned(),
            ),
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
