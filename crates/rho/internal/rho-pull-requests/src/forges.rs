//! The names of hosts and programs, as rho takes them from a person.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// A forge's host as rho keeps every host: in lowercase, with no scheme,
/// user, port or path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct ForgeHost(String);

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

/// A program a person names. Never a path relative to a working directory,
/// which a repository could then supply.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub enum ForgeProgram {
    /// An absolute path.
    At(PathBuf),
    /// `~/…`: this path from the user's home.
    InHome(PathBuf),
    /// A bare name, found where a terminal finds it. It holds only what
    /// `is_plain_name` allows, so a login shell reads it as one word.
    Named(String),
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
#[path = "forges_tests.rs"]
mod tests;
