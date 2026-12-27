//! The addresses the daemon listens on itself, as a private file in its
//! state directory says. The daemon reads it as it starts and as it changes.
//! Without the file it listens on none, and one it does not understand opens
//! no port, as guessing could serve more than was asked for.

use std::{fmt, io, net::SocketAddr, path::Path};

use rho_protocol::{ClientEnvironment, NetworkService};
use rho_providers::credentials::CredentialStoreBackend;
use serde::{Deserialize, Deserializer};

use crate::app::mcp_server::Settings;

/// The record's file in the daemon's state directory
/// ([`crate::daemon::DaemonPaths::state_dir`]).
const FILE: &str = "network.json";

/// The version of the record this rho reads.
const VERSION: u32 = 1;

/// The record, read.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ListenRecord {
    #[serde(rename = "version", deserialize_with = "this_version")]
    _version: u32,
    /// The store that keeps every token, code and link the addresses take;
    /// the daemon's own when absent.
    #[serde(default, deserialize_with = "backend")]
    pub(super) credential_store: Option<CredentialStoreBackend>,
    /// What the MCP server is set to, whichever address a call comes to.
    #[serde(default)]
    pub(super) mcp: Settings,
    pub(super) addresses: Vec<ListenAddress>,
}

impl ListenRecord {
    /// Whether an address serves what `service` says one does.
    pub(super) fn serves(&self, service: fn(Serves) -> bool) -> bool {
        self.addresses.iter().any(|entry| service(entry.serves))
    }
}

/// One address, and what is served there.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ListenAddress {
    pub(super) address: SocketAddr,
    pub(super) serves: Serves,
    /// `Host` names taken besides loopback's and the address's own.
    #[serde(default)]
    pub(super) allowed_hosts: Vec<String>,
    /// Browser `Origin`s taken; a request with any other is refused.
    #[serde(default)]
    pub(super) allowed_origins: Vec<String>,
    /// The environment its clients' sessions start from; when absent, the
    /// daemon's own, without what trusts projects' code or says which
    /// session it is of.
    #[serde(default)]
    pub(super) environment: Option<ClientEnvironment>,
}

/// What an address serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Serves {
    Bridge,
    Mcp,
    Both,
}

impl Serves {
    pub(super) fn bridge(self) -> bool {
        matches!(self, Self::Bridge | Self::Both)
    }

    pub(super) fn mcp(self) -> bool {
        matches!(self, Self::Mcp | Self::Both)
    }

    pub(super) fn services(self) -> Vec<NetworkService> {
        [
            (self.bridge(), NetworkService::Bridge),
            (self.mcp(), NetworkService::Mcp),
        ]
        .into_iter()
        .filter_map(|(serves, service)| serves.then_some(service))
        .collect()
    }
}

/// [`VERSION`]: every other number is refused, as no rho wrote one below it.
fn this_version<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let version = u32::deserialize(deserializer)?;
    if version != VERSION {
        return Err(serde::de::Error::custom("not a version there was"));
    }
    Ok(version)
}

fn backend<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<CredentialStoreBackend>, D::Error> {
    let name = String::deserialize(deserializer)?;
    CredentialStoreBackend::parse(&name)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

/// Why a record there is was not read. It never quotes the record, which
/// may hold secrets in an environment, so it leaves out what serde says.
#[derive(Debug)]
pub(super) enum Unread {
    Io(String),
    /// Not a record of [`VERSION`], where reading it stopped.
    Malformed {
        line: usize,
        column: usize,
    },
    /// Of a version after [`VERSION`].
    Newer,
}

impl Unread {
    fn malformed(error: &serde_json::Error) -> Self {
        Self::Malformed {
            line: error.line(),
            column: error.column(),
        }
    }
}

impl fmt::Display for Unread {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "could not read {FILE}: {error}"),
            Self::Malformed { line, column } => {
                write!(
                    formatter,
                    "could not read {FILE}: line {line}, column {column}"
                )
            }
            Self::Newer => write!(formatter, "{FILE} is from a newer rho; update rho"),
        }
    }
}

/// What the file holds, `None` when there is none, or why it cannot be read.
pub(super) type Saved = Result<Option<Vec<u8>>, String>;

/// The file in `state_dir` as it is now. Blocking.
pub(super) fn read(state_dir: &Path) -> Saved {
    match std::fs::read(state_dir.join(FILE)) {
        Ok(json) => Ok(Some(json)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// The record `saved` holds.
pub(super) fn record(saved: &Saved) -> Result<Option<ListenRecord>, Unread> {
    let json = saved.as_ref().map_err(|why| Unread::Io(why.clone()))?;
    json.as_deref().map(parse).transpose()
}

fn parse(json: &[u8]) -> Result<ListenRecord, Unread> {
    /// Read first, as another version may hold anything else.
    #[derive(Deserialize)]
    struct Versioned {
        version: u32,
    }
    let Versioned { version } =
        serde_json::from_slice(json).map_err(|error| Unread::malformed(&error))?;
    if version > VERSION {
        return Err(Unread::Newer);
    }
    serde_json::from_slice(json).map_err(|error| Unread::malformed(&error))
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;
