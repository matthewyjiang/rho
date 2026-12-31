//! The addresses the daemon listens on itself, as a private file in its
//! state directory says. The daemon reads it as it starts and as it changes.
//! Without the file it listens on none, and one it does not understand opens
//! no port, as guessing could serve more than was asked for.

use std::{fmt, io, net::SocketAddr, path::Path};

use rho_protocol::{ClientEnvironment, NetworkService};
use rho_providers::credentials::CredentialStoreBackend;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::app::mcp_server::Settings;

/// The record's file in the daemon's state directory
/// ([`rho_daemon_link::daemon::DaemonPaths::state_dir`]).
const FILE: &str = "network.json";

/// The version of the record this rho reads.
const VERSION: u32 = 1;

/// The record, read.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::app) struct ListenRecord {
    #[serde(rename = "version", deserialize_with = "this_version")]
    _version: u32,
    /// The store that keeps every token, code and link the addresses take;
    /// the daemon's own when absent.
    #[serde(
        default,
        deserialize_with = "backend",
        serialize_with = "backend_name",
        skip_serializing_if = "Option::is_none"
    )]
    pub(in crate::app) credential_store: Option<CredentialStoreBackend>,
    /// What the MCP server is set to, whichever address a call comes to.
    #[serde(default)]
    pub(in crate::app) mcp: Settings,
    pub(in crate::app) addresses: Vec<ListenAddress>,
}

impl ListenRecord {
    /// `state_dir`'s record, empty when there is none. Blocking.
    pub(in crate::app) fn load(state_dir: &Path) -> anyhow::Result<Self> {
        let record = record(&read(state_dir)).map_err(|unread| anyhow::anyhow!("{unread}"))?;
        Ok(record.unwrap_or(Self {
            _version: VERSION,
            credential_store: None,
            mcp: Settings::default(),
            addresses: Vec::new(),
        }))
    }

    /// Puts `new` in place of the address that serves `serves` alone. What
    /// else is served stays as it is, with its credential store for both.
    pub(in crate::app) fn replace(
        &mut self,
        serves: Serves,
        new: Option<ListenAddress>,
        credential_store: Option<CredentialStoreBackend>,
    ) -> anyhow::Result<()> {
        self.addresses.retain(|entry| entry.serves != serves);
        let Some(new) = new else { return Ok(()) };
        anyhow::ensure!(
            self.addresses
                .iter()
                .all(|entry| entry.address != new.address),
            "Rho serves something else on {} already; pass --http with another port",
            new.address
        );
        if self.addresses.is_empty() {
            self.credential_store = credential_store;
        }
        self.addresses.push(new);
        Ok(())
    }

    /// Writes it for the daemon to follow, or no file when it names no
    /// address. Blocking.
    pub(in crate::app) fn save(&self, state_dir: &Path) -> anyhow::Result<()> {
        let json = (!self.addresses.is_empty())
            .then(|| serde_json::to_vec_pretty(self))
            .transpose()?;
        Ok(write(state_dir, &Ok(json))?)
    }

    /// The address that serves what `service` says one does.
    pub(in crate::app) fn serving(self, service: fn(Serves) -> bool) -> Option<ListenAddress> {
        let mut addresses = self.addresses.into_iter();
        addresses.find(|entry| service(entry.serves))
    }

    /// Whether an address serves what `service` says one does.
    pub(in crate::app) fn serves(&self, service: fn(Serves) -> bool) -> bool {
        self.addresses.iter().any(|entry| service(entry.serves))
    }
}

/// One address, and what is served there.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::app) struct ListenAddress {
    pub(in crate::app) address: SocketAddr,
    pub(in crate::app) serves: Serves,
    /// `Host` names taken besides loopback's and the address's own.
    #[serde(default)]
    pub(in crate::app) allowed_hosts: Vec<String>,
    /// Browser `Origin`s taken; a request with any other is refused.
    #[serde(default)]
    pub(in crate::app) allowed_origins: Vec<String>,
    /// The environment its clients' sessions start from; when absent, the
    /// daemon's own, without what trusts projects' code or says which
    /// session it is of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::app) environment: Option<ClientEnvironment>,
    /// Where clients reach the bridge, when through a TLS proxy. A rho from
    /// before 3.38 reads no record that has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::app) url: Option<String>,
}

/// What an address serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::app) enum Serves {
    Bridge,
    Mcp,
    Both,
}

impl Serves {
    pub(in crate::app) fn bridge(self) -> bool {
        matches!(self, Self::Bridge | Self::Both)
    }

    pub(in crate::app) fn mcp(self) -> bool {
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

fn backend_name<S: Serializer>(
    backend: &Option<CredentialStoreBackend>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    backend
        .map(CredentialStoreBackend::as_str)
        .serialize(serializer)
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
pub(in crate::app) type Saved = Result<Option<Vec<u8>>, String>;

/// The file in `state_dir` as it is now. Blocking.
pub(in crate::app) fn read(state_dir: &Path) -> Saved {
    match std::fs::read(state_dir.join(FILE)) {
        Ok(json) => Ok(Some(json)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// Makes the file what [`read`] `saved`. Blocking.
pub(in crate::app) fn write(state_dir: &Path, saved: &Saved) -> io::Result<()> {
    let file = state_dir.join(FILE);
    match saved {
        Ok(Some(json)) => rho_atomic_file::write_bytes_atomically(&file, json),
        Ok(None) => match std::fs::remove_file(&file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
        // Nothing was written over a file that could not be read.
        Err(_) => Ok(()),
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
