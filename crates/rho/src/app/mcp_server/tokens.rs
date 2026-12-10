//! The bearer tokens `rho mcp serve --http` accepts, kept in rho's
//! credential store: one entry holds every token's name, access, allowed
//! workspaces, the linked machines it reaches with its folders on each,
//! and the SHA-256 of its secret. The secret itself is shown once, by
//! `rho mcp token rotate`, and never stored.
//!
//! Keeping them in the credential store, rather than in config, puts all of
//! a token's state behind the store's protection and adds no config keys.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::Context;
use rho_providers::credentials::CredentialStore;
use serde::{Deserialize, Serialize};

use super::token_store::{self, StoredSet};
use crate::{
    app::{
        http_guard::{find_by_secret, new_secret, sha256_hex, validate_name},
        session_control::OutsideGrant,
    },
    caller_context::{Access, Scope, Workspaces},
};

/// The credential-store account that holds the token set.
pub(crate) const ACCOUNT: &str = "mcp-serve-tokens";

/// Prefix of every secret, so one found in a log or a paste is recognizable.
const SECRET_PREFIX: &str = "rho_mcp_";

/// Every token the HTTP server accepts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TokenSet {
    pub(crate) tokens: Vec<TokenRecord>,
}

/// One token: its name, what it grants, and its secret's hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TokenRecord {
    pub(crate) name: String,
    pub(crate) access: Access,
    /// Canonical directories whose sessions the token reaches, with
    /// everything under them.
    pub(crate) workspaces: Vec<PathBuf>,
    /// The machines linked with this one the token reaches, by name, each
    /// with the folders it reaches there, which are that machine's paths;
    /// it reaches no other. An earlier rho reads none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) machines: BTreeMap<String, Workspaces>,
    /// Hex SHA-256 of the secret.
    sha256: String,
}

impl TokenRecord {
    pub(crate) fn grant(&self) -> OutsideGrant {
        OutsideGrant::token(
            self.name.clone(),
            Scope::of(self.access, Workspaces::Only(self.workspaces.clone())),
            self.machines.clone(),
        )
    }
}

/// What `rotate` changes about a token. A field left `None` keeps the
/// token's current value, and a new token needs its workspaces.
pub(crate) struct Rotation {
    pub(crate) access: Option<Access>,
    /// Directories the token reaches; empty keeps the current ones.
    pub(crate) workspaces: Vec<PathBuf>,
    /// The linked machines it reaches, as `--machine` names them; `None`
    /// keeps the current ones, and a new token reaches none.
    pub(crate) machines: Option<Vec<MachineArgument>>,
}

/// One `--machine NAME[:PATH]`: a linked machine the token reaches, by its
/// name or its daemon's id, in folder `PATH` on it, or in any folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MachineArgument {
    pub(crate) machine: String,
    pub(crate) folder: Option<PathBuf>,
}

impl std::str::FromStr for MachineArgument {
    type Err = String;

    fn from_str(argument: &str) -> Result<Self, String> {
        let (machine, folder) = match argument.split_once(':') {
            Some((machine, folder)) => (machine, Some(folder)),
            None => (argument, None),
        };
        if machine.is_empty() || machine.chars().any(char::is_whitespace) {
            return Err(format!(
                "{argument:?} names no machine: give a linked machine's name, as `rho machines list` shows it, then `:` and a folder on it, if any"
            ));
        }
        let folder = folder
            .map(|folder| {
                let steps = folder.split(['/', '\\']).any(|part| part == "..");
                if absolute_anywhere(folder) && !steps {
                    Ok(PathBuf::from(folder))
                } else {
                    Err(format!(
                        "folder {folder:?} on {machine} is not a plain absolute path on that machine"
                    ))
                }
            })
            .transpose()?;
        Ok(Self {
            machine: machine.to_owned(),
            folder,
        })
    }
}

/// Whether `path` is absolute on a Unix machine or a Windows one: the
/// machine it names may be either.
fn absolute_anywhere(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || path.starts_with('\\')
        || (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'))
}

/// The machines `arguments` name, each with the folders named for it: any
/// folder when one of its arguments names none.
fn machines_of(arguments: &[MachineArgument]) -> BTreeMap<String, Workspaces> {
    let mut machines: BTreeMap<String, Workspaces> = BTreeMap::new();
    for MachineArgument { machine, folder } in arguments {
        let named = match folder {
            Some(folder) => Workspaces::Only(vec![folder.clone()]),
            None => Workspaces::Any,
        };
        let either = match machines.remove(machine) {
            Some(before) => before.union(&named),
            None => named,
        };
        machines.insert(machine.clone(), either);
    }
    machines
}

impl StoredSet for TokenSet {
    const ACCOUNT: &'static str = ACCOUNT;
    const WHAT: &'static str = "MCP server tokens";
}

impl TokenSet {
    /// The set saved in `store`; empty when none is.
    pub(crate) fn load(store: &dyn CredentialStore) -> anyhow::Result<Self> {
        token_store::load(store)
    }

    #[cfg(test)]
    pub(crate) fn save(&self, store: &dyn CredentialStore) -> anyhow::Result<()> {
        token_store::save(self, store)
    }

    /// Gives token `name` a new secret, creating the token if it does not
    /// exist, and returns the secret. Old secrets stop working.
    pub(crate) fn rotate(&mut self, name: &str, rotation: Rotation) -> anyhow::Result<String> {
        validate_name("token", name)?;
        let workspaces = rotation
            .workspaces
            .iter()
            .map(|path| canonical_dir(path))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let machines = rotation.machines.as_deref().map(machines_of);
        let secret = new_secret(SECRET_PREFIX);
        let sha256 = sha256_hex(&secret);
        match self.tokens.iter_mut().find(|token| token.name == name) {
            Some(token) => {
                token.sha256 = sha256;
                if let Some(access) = rotation.access {
                    token.access = access;
                }
                if !workspaces.is_empty() {
                    token.workspaces = workspaces;
                }
                if let Some(machines) = machines {
                    token.machines = machines;
                }
            }
            None => {
                if workspaces.is_empty() {
                    anyhow::bail!(
                        "a new token needs at least one --workspace: the directories whose sessions it may reach"
                    );
                }
                self.tokens.push(TokenRecord {
                    name: name.to_owned(),
                    access: rotation.access.unwrap_or(Access::Read),
                    workspaces,
                    machines: machines.unwrap_or_default(),
                    sha256,
                });
            }
        }
        Ok(secret)
    }

    /// Removes token `name`; whether it existed.
    pub(crate) fn revoke(&mut self, name: &str) -> bool {
        let before = self.tokens.len();
        self.tokens.retain(|token| token.name != name);
        self.tokens.len() != before
    }

    /// The token whose secret `presented` is, if any. Compares against
    /// every token, each in constant time, so the time taken does not tell
    /// which matched.
    pub(crate) fn authenticate(&self, presented: &str) -> Option<&TokenRecord> {
        find_by_secret(&self.tokens, presented, |token| &token.sha256)
    }
}

fn canonical_dir(path: &Path) -> anyhow::Result<PathBuf> {
    let resolved = path
        .canonicalize()
        .with_context(|| format!("workspace {}", path.display()))?;
    if !resolved.is_dir() {
        anyhow::bail!("workspace {} is not a directory", path.display());
    }
    Ok(resolved)
}

#[cfg(test)]
#[path = "tokens_tests.rs"]
mod tests;
