//! The addresses the daemon listens on itself, as a private file in its
//! state directory says. The daemon reads it as it starts and as it is told
//! of a change (`NetworkHandle::apply`). Without the file it listens on none,
//! and one it does not understand opens no port, as guessing could serve more
//! than was asked for.

use std::{fmt, io, net::SocketAddr, path::Path};

use anyhow::Context as _;
use rho_protocol::{BridgeUrl, ClientEnvironment, NetworkService};
use rho_providers::credentials::CredentialStoreBackend;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::hosted::for_other_machines;
use crate::{app::mcp_server::Settings, daemon};

/// The record's file in the daemon's state directory
/// ([`crate::daemon::DaemonPaths::state_dir`]).
const FILE: &str = "network.json";

/// The version of the record this rho reads and writes. A later optional
/// field needs another only where an earlier rho, which refuses a field it
/// does not know, would do worse than that.
//
// 1 was only ever read: no rho wrote it. The rhos that read it refuse what
// was added since as damaged, but a later version as a newer rho's.
const VERSION: u32 = 2;

/// The record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::app) struct ListenRecord {
    version: Version,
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
    /// Whether an address serves what `service` says one does.
    pub(in crate::app) fn serves(&self, service: fn(Serves) -> bool) -> bool {
        self.addresses.iter().any(|entry| service(entry.serves))
    }

    /// Whether the daemon is to listen on `address`.
    pub(in crate::app) fn names(&self, address: SocketAddr) -> bool {
        self.addresses.iter().any(|entry| entry.address == address)
    }
}

/// One address, and what is served there.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::app) struct ListenAddress {
    pub(in crate::app) address: SocketAddr,
    pub(in crate::app) serves: Serves,
    /// The bridge's address as devices are told it, where that is another,
    /// as behind a TLS proxy.
    #[serde(
        default,
        deserialize_with = "bridge_url",
        serialize_with = "bridge_url_text",
        skip_serializing_if = "Option::is_none"
    )]
    pub(in crate::app) url: Option<BridgeUrl>,
    /// `Host` names taken besides loopback's and the address's own.
    #[serde(default)]
    pub(in crate::app) allowed_hosts: Vec<String>,
    /// Browser `Origin`s taken; a request with any other is refused.
    #[serde(default)]
    pub(in crate::app) allowed_origins: Vec<String>,
    /// The environment its clients' sessions start from; when absent, the
    /// daemon's own. Without what trusts projects' code or says which
    /// session it is of, as [`change`] writes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(in crate::app) environment: Option<ClientEnvironment>,
}

impl ListenAddress {
    /// Whether `other` is listened on and served just as this is, whatever
    /// devices are told.
    pub(super) fn listens_like(&self, other: &Self) -> bool {
        let Self {
            address,
            serves,
            url: _,
            allowed_hosts,
            allowed_origins,
            environment,
        } = self;
        *address == other.address
            && *serves == other.serves
            && *allowed_hosts == other.allowed_hosts
            && *allowed_origins == other.allowed_origins
            && *environment == other.environment
    }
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Version;

impl Serialize for Version {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        VERSION.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let version = u32::deserialize(deserializer)?;
        if version != VERSION {
            return Err(serde::de::Error::custom("not a version there was"));
        }
        Ok(Self)
    }
}

/// Only of one that is there.
fn backend_name<S: Serializer>(
    backend: &Option<CredentialStoreBackend>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    backend
        .map(CredentialStoreBackend::as_str)
        .serialize(serializer)
}

fn backend<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<CredentialStoreBackend>, D::Error> {
    let name = String::deserialize(deserializer)?;
    CredentialStoreBackend::parse(&name)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

/// Only of one that is there.
fn bridge_url_text<S: Serializer>(
    url: &Option<BridgeUrl>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    url.as_ref().map(BridgeUrl::as_str).serialize(serializer)
}

fn bridge_url<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<BridgeUrl>, D::Error> {
    let url = String::deserialize(deserializer)?;
    url.parse().map(Some).map_err(serde::de::Error::custom)
}

/// Why a record there is was not read. It never quotes the record, which
/// may hold secrets in an environment, so it leaves out what serde says.
#[derive(Debug)]
pub(in crate::app) enum Unread {
    Io(io::Error),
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

impl std::error::Error for Unread {}

/// Has `edit` change the record in `state_dir`, `None` where there is none,
/// and saves it whole, for its user alone; one `edit` leaves `None` is
/// deleted. Changes at once, of any process, take turns, so none is lost.
/// Nothing is written where `edit` fails, where the record there does not
/// read, or where the new one would not. A running daemon listens by it once
/// told to (`NetworkHandle::apply`), or, for one of its own, through
/// `NetworkHandle::change`. Blocking.
pub(in crate::app) fn change<T>(
    state_dir: &Path,
    edit: impl FnOnce(&mut Option<ListenRecord>) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    change_while(state_dir, edit, || Ok(()))
}

/// [`change`], writing only while what `permit` gives is held, and not at
/// all where it fails.
pub(super) fn change_while<T, P>(
    state_dir: &Path,
    edit: impl FnOnce(&mut Option<ListenRecord>) -> anyhow::Result<T>,
    permit: impl FnOnce() -> anyhow::Result<P>,
) -> anyhow::Result<T> {
    daemon::create_private_dir(state_dir)
        .with_context(|| format!("could not create {}", state_dir.display()))?;
    let _lock = lock(state_dir)?;
    let before = read(state_dir)?;
    let mut record = before.clone();
    let changed = edit(&mut record)?;
    for entry in record.iter_mut().flat_map(|record| &mut record.addresses) {
        entry.environment = entry.environment.take().map(for_other_machines);
    }
    if record == before {
        return Ok(changed);
    }
    let json = record.as_ref().map(readable).transpose()?;
    let _permitted = permit()?;
    write(&state_dir.join(FILE), json.as_deref())
        .with_context(|| format!("could not save {FILE}"))?;
    // No failure of the change, which every process sees from here on.
    if let Err(error) = daemon::sync_dir(state_dir) {
        tracing::warn!(%error, "a power cut could undo the change of {FILE}");
    }
    Ok(changed)
}

/// `record` as saved, once it is known to read back as it is.
fn readable(record: &ListenRecord) -> anyhow::Result<Vec<u8>> {
    let mut json = serde_json::to_vec_pretty(record)?;
    json.push(b'\n');
    let reads = parse(&json).is_ok_and(|read| read == *record);
    anyhow::ensure!(reads, "not saving {FILE}: it would not read back");
    Ok(json)
}

/// Makes `json` the file at `path`, or deletes it for `None`.
fn write(path: &Path, json: Option<&[u8]>) -> io::Result<()> {
    match json {
        Some(json) => crate::config_writer::write_bytes_atomically(path, json),
        None => match std::fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
    }
}

/// The lock a change holds from its read to its write, released as this
/// drops, also if this process dies.
struct Locked(std::fs::File);

impl Drop for Locked {
    /// Closing the file would not do: a program being started just then has
    /// a copy of it until it runs.
    fn drop(&mut self) {
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

fn lock(state_dir: &Path) -> anyhow::Result<Locked> {
    let path = state_dir.join(FILE).with_extension("lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("could not open {}", path.display()))?;
    fs2::FileExt::lock_exclusive(&lock)
        .with_context(|| format!("could not lock {}", path.display()))?;
    Ok(Locked(lock))
}

/// Where the record of a daemon whose state is in `state_dir` is.
pub(in crate::app) fn path(state_dir: &Path) -> std::path::PathBuf {
    state_dir.join(FILE)
}

/// The record in `state_dir`; `None` when there is none. Blocking.
pub(in crate::app) fn read(state_dir: &Path) -> Result<Option<ListenRecord>, Unread> {
    match std::fs::read(state_dir.join(FILE)) {
        Ok(json) => parse(&json).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Unread::Io(error)),
    }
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
