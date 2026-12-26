//! A daemon client's environment variables (#1659), with their names
//! matched as this machine's OS matches them. Windows ignores case in
//! variable names, so a client there sends its `PATH` as `Path`, which a
//! child the daemon starts finds as `PATH`; other systems keep names that
//! differ in case apart. [`crate::session_environment::Ambient`]'s
//! lookups, its client credentials and the daemon host's lookups of a
//! client's variables by name go through [`ClientVariables`] or [`find`],
//! and a child is given each variable under the name and with the value the
//! client sent. The few variables `rho_tools` reads from a tool's process
//! environment still match names exactly.

use std::collections::BTreeMap;

/// A daemon client's variables, each under the name it was sent with, its
/// lookups and removals matching names as [`same_name`] does.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct ClientVariables(BTreeMap<String, String>);

impl ClientVariables {
    /// Variable `name`, as [`find`] finds it.
    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        find(self.iter(), name)
    }

    /// Removes variable `name`, under every name that matches it.
    pub(crate) fn remove(&mut self, name: &str) {
        self.0.retain(|set, _| !same_name(set, name));
    }

    /// Sets variable `name` to `value`, in place of any that matches it.
    pub(crate) fn insert(&mut self, name: String, value: String) {
        self.remove(&name);
        self.0.insert(name, value);
    }

    /// Every variable, under the name and with the value the client sent.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }

    /// How many variables there are.
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

impl FromIterator<(String, String)> for ClientVariables {
    fn from_iter<I: IntoIterator<Item = (String, String)>>(variables: I) -> Self {
        Self(variables.into_iter().collect())
    }
}

/// The value of variable `name` among a client's `variables`, its name
/// matched as [`same_name`] matches it. Of several that match, which a
/// client can send only from a system that keeps them apart, the last is
/// the one a child started with them all sees: `std` on Windows keeps the
/// later value of two names it takes for one.
pub(crate) fn find<'a>(
    variables: impl IntoIterator<Item = (&'a str, &'a str)>,
    name: &str,
) -> Option<&'a str> {
    variables
        .into_iter()
        .filter(|(set, _)| same_name(set, name))
        .last()
        .map(|(_, value)| value)
}

/// Whether the variable `name` is a provider credential, its name matched
/// as [`find`] matches it: on Windows `openai_api_key` is the
/// `OPENAI_API_KEY` a child there reads. Every credential name rho reads is
/// uppercase.
pub(crate) fn is_credential(name: &str) -> bool {
    rho_providers::is_credential_env_var(name)
        || (cfg!(windows) && rho_providers::is_credential_env_var(&name.to_ascii_uppercase()))
}

/// Whether a variable set as `set` is the one named `name`: on Windows,
/// which ignores case in names, `Path` is `PATH`; elsewhere names must be
/// equal. Only ASCII case is folded, enough for every name rho reads.
pub(crate) fn same_name(set: &str, name: &str) -> bool {
    if cfg!(windows) {
        set.eq_ignore_ascii_case(name)
    } else {
        set == name
    }
}

#[cfg(test)]
#[path = "client_variables_tests.rs"]
mod tests;
