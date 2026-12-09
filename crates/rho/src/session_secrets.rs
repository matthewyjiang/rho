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

/// The shortest value a session takes as a secret. The mask replaces every
/// occurrence of every value given for as long as the session is loaded, so
/// a short one would mask ordinary words and numbers in all tool text, and
/// show the agent where a guessable value appears. API keys and tokens run
/// far longer (36 to 51 characters for Exa, GitHub, and OpenAI keys); this
/// only stops an accidental short answer.
pub(crate) const MIN_SECRET_CHARS: usize = 8;

/// Which turn of a session a secret is asked for and given in: one that
/// ended takes no secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SecretTurn(u64);

/// Why the session took no secret it was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum GiveRefused {
    #[error("the turn that asked for the secret has ended")]
    TurnEnded,
    #[error("a secret must be at least {MIN_SECRET_CHARS} characters; this one has {0}")]
    TooShort(usize),
}

/// The secrets of one loaded session. Clones share them.
#[derive(Clone, Default)]
pub(crate) struct SessionSecrets(Arc<RwLock<Held>>);

#[derive(Default)]
struct Held {
    /// The turn running now, as [`SessionSecrets::end_turn`] counts them.
    turn: u64,
    /// What the session's processes get, until the turn that asked ends.
    active: BTreeMap<EnvName, Zeroizing<String>>,
    /// Every value given since the session loaded, which tool text never
    /// shows.
    given: Vec<(EnvName, Zeroizing<String>)>,
}

impl SessionSecrets {
    /// The turn running now, which a secret ask names.
    pub(crate) fn turn(&self) -> SecretTurn {
        SecretTurn(self.0.read().unwrap_or_else(PoisonError::into_inner).turn)
    }

    /// Gives the session's processes `value` as `name` until
    /// [`Self::end_turn`], replacing any value `name` had, when `turn`, the
    /// turn that asked, still runs.
    pub(crate) fn give(
        &self,
        name: EnvName,
        value: Zeroizing<String>,
        turn: SecretTurn,
    ) -> Result<(), GiveRefused> {
        let chars = value.chars().count();
        if chars < MIN_SECRET_CHARS {
            return Err(GiveRefused::TooShort(chars));
        }
        let mut held = self.0.write().unwrap_or_else(PoisonError::into_inner);
        if SecretTurn(held.turn) != turn {
            return Err(GiveRefused::TurnEnded);
        }
        held.active.insert(name.clone(), value.clone());
        held.given.retain(|(_, given)| given != &value);
        held.given.push((name, value));
        Ok(())
    }

    /// The turn ended: no process started from now on gets the secrets, and
    /// an ask it made takes none. Whether any was active, so the caller
    /// rebuilds the processes' environment only then. The values stay
    /// masked in tool text.
    pub(crate) fn end_turn(&self) -> bool {
        let mut held = self.0.write().unwrap_or_else(PoisonError::into_inner);
        held.turn += 1;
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

    /// The names of the secrets the session's processes get now.
    pub(crate) fn names(&self) -> Vec<EnvName> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .active
            .keys()
            .cloned()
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
            .field("turn", &held.turn)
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
    /// `[secret NAME]`, in one pass from the left, the longest value where
    /// two start at one place, so a mask is never searched again.
    pub(crate) fn filter_str<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let held = (self.0).0.read().unwrap_or_else(PoisonError::into_inner);
        // Where each value next appears at or after `cursor`; searched again
        // only once a mask passes it, so each value is scanned about once.
        let mut next: Vec<Option<usize>> = held
            .given
            .iter()
            .map(|(_, value)| text.find(value.as_str()))
            .collect();
        let mut masked = String::new();
        let mut cursor = 0;
        loop {
            let found = next
                .iter()
                .zip(&held.given)
                .filter_map(|(at, (name, value))| {
                    Some((at.as_ref().copied()?, std::cmp::Reverse(value.len()), name))
                })
                .min();
            let Some((at, std::cmp::Reverse(len), name)) = found else {
                break;
            };
            masked.push_str(&text[cursor..at]);
            masked.push_str(&format!("[secret {name}]"));
            cursor = at + len;
            for (at, (_, value)) in next.iter_mut().zip(&held.given) {
                if at.is_some_and(|at| at < cursor) {
                    *at = text[cursor..]
                        .find(value.as_str())
                        .map(|found| found + cursor);
                }
            }
        }
        if cursor == 0 {
            return Cow::Borrowed(text);
        }
        masked.push_str(&text[cursor..]);
        Cow::Owned(masked)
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
