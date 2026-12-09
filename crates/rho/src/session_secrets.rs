//! Secrets a person gave a session through `request_secret`: each reaches
//! the commands the session and its delegated agents run as an environment
//! variable until the turn that asked ends, but not workflow runs, which
//! outlive it, and never reaches the agent. The session keeps every
//! value it was given, for as long as it is loaded, so the tool text filter
//! ([`SecretFilter`]) shows `[secret NAME]` wherever a command echoes one.
//!
//! The values live only in this process's memory: never in the session's
//! file, a log, or `Debug` output.

use std::{
    borrow::Cow,
    collections::BTreeMap,
    fmt,
    sync::{Arc, PoisonError, RwLock},
};

use zeroize::Zeroizing;

/// The environment variable a session secret goes by: ASCII letters,
/// digits, and `_`, not starting with a digit, and none the system or rho
/// relies on ([`EnvNameError::Reserved`]).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct EnvName(String);

/// Why a name cannot hold a session secret.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum EnvNameError {
    #[error("a secret's name must not be empty")]
    Empty,
    #[error("`{0}` is not an environment variable name: use ASCII letters, digits, and `_`, not starting with a digit")]
    Invalid(String),
    #[error("`{0}` is a variable the system or rho relies on; choose another name")]
    Reserved(String),
}

/// Names the loader, the shell, or rho itself reads, which a secret would
/// otherwise replace in every command: the search path, the home and temp
/// directories, the shell's startup files, and the dynamic loader's hooks.
const RESERVED: &[&str] = &[
    "PATH", "HOME", "SHELL", "USER", "LOGNAME", "PWD", "TMPDIR", "TMP", "TEMP", "IFS", "ENV",
    "BASH_ENV", "ZDOTDIR",
];

/// Prefixes of names the same holds for: the dynamic loaders' and rho's own.
const RESERVED_PREFIXES: &[&str] = &["LD_", "DYLD_", "RHO_"];

impl EnvName {
    /// `name` as a secret's name, or why it cannot be one. Reserved names
    /// are matched without regard to ASCII case, as Windows reads them.
    pub(crate) fn parse(name: &str) -> Result<Self, EnvNameError> {
        let mut chars = name.chars();
        let Some(first) = chars.next() else {
            return Err(EnvNameError::Empty);
        };
        if !(first.is_ascii_alphabetic() || first == '_')
            || !chars.all(|char| char.is_ascii_alphanumeric() || char == '_')
        {
            return Err(EnvNameError::Invalid(name.to_owned()));
        }
        let upper = name.to_ascii_uppercase();
        if RESERVED.contains(&upper.as_str())
            || RESERVED_PREFIXES
                .iter()
                .any(|prefix| upper.starts_with(prefix))
        {
            return Err(EnvNameError::Reserved(name.to_owned()));
        }
        Ok(Self(name.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for EnvName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// The secrets of one loaded session. Clones share them.
#[derive(Clone, Default)]
pub(crate) struct SessionSecrets(Arc<RwLock<Held>>);

#[derive(Default)]
struct Held {
    /// What the session's processes get, until the turn that asked ends.
    active: BTreeMap<EnvName, Zeroizing<String>>,
    /// Every value given since the session loaded, which tool text never
    /// shows, longest first, so a value that holds another is masked whole.
    given: Vec<(EnvName, Zeroizing<String>)>,
}

impl SessionSecrets {
    /// Gives the session's processes `value` as `name` until
    /// [`Self::end_turn`], replacing any value `name` had.
    pub(crate) fn give(&self, name: EnvName, value: Zeroizing<String>) {
        let mut held = self.0.write().unwrap_or_else(PoisonError::into_inner);
        held.active.insert(name.clone(), value.clone());
        held.given.retain(|(_, given)| given != &value);
        held.given.push((name, value));
        held.given
            .sort_by_key(|(_, value)| std::cmp::Reverse(value.len()));
    }

    /// The turn that asked ended: no process started from now on gets the
    /// secrets. Whether any was active, so the caller rebuilds the process
    /// environment only then. The values stay masked in tool text.
    pub(crate) fn end_turn(&self) -> bool {
        let mut held = self.0.write().unwrap_or_else(PoisonError::into_inner);
        let any = !held.active.is_empty();
        held.active.clear();
        any
    }

    /// The variables a process started now gets, names with values.
    pub(crate) fn variables(&self) -> Vec<(String, String)> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .active
            .iter()
            .map(|(name, value)| (name.0.clone(), value.as_str().to_owned()))
            .collect()
    }

    /// The filter that masks every value given to the session in tool text.
    pub(crate) fn filter(&self) -> SecretFilter {
        SecretFilter(self.clone())
    }
}

/// Names only, never a value.
impl fmt::Debug for SessionSecrets {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let held = self.0.read().unwrap_or_else(PoisonError::into_inner);
        formatter
            .debug_struct("SessionSecrets")
            .field("active", &held.active.keys().collect::<Vec<_>>())
            .field("given", &held.given.len())
            .finish()
    }
}

/// Shows `[secret NAME]` in tool text for every value given to the session.
#[derive(Clone, Debug, Default)]
pub(crate) struct SecretFilter(SessionSecrets);

impl SecretFilter {
    /// `text` with every value given to the session shown as
    /// `[secret NAME]`.
    pub(crate) fn filter_str<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let held = (self.0).0.read().unwrap_or_else(PoisonError::into_inner);
        let mut masked = Cow::Borrowed(text);
        for (name, value) in &held.given {
            if masked.contains(value.as_str()) {
                masked = Cow::Owned(masked.replace(value.as_str(), &format!("[secret {name}]")));
            }
        }
        masked
    }
}

impl rho_sdk::tool::ToolTextFilter for SecretFilter {
    fn filter<'a>(&self, text: &'a str) -> Cow<'a, str> {
        self.filter_str(text)
    }
}

#[cfg(test)]
#[path = "session_secrets_tests.rs"]
mod tests;
