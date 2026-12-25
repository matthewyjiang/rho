//! `servers/<id>.json`: what one running server records about itself
//! ([`running_records`]).

use std::path::Path;

use rho_providers::credentials::CredentialStoreBackend;
use serde::{Deserialize, Serialize};

use crate::app::running_records::{self, Registration, Running};

/// The records' directory, under `<rho home>/mcp-serve`.
const SERVERS: &str = "servers";

/// What one running server records about itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ServerRecord {
    #[serde(flatten)]
    pub(crate) transport: RecordedTransport,
    pub(crate) pid: u32,
    /// Unix time, in seconds.
    pub(crate) started_at: u64,
}

/// How a server's clients reach it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case")]
pub(crate) enum RecordedTransport {
    Stdio,
    Http {
        /// The URL it serves on, as it printed it.
        url: String,
        /// `CredentialStoreBackend::as_str` of the store it reads its tokens
        /// from until it stops. Absent from an earlier rho's record.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        credential_store: Option<String>,
    },
}

/// Records `record` as server `id`'s in `dir`, `<rho home>/mcp-serve`, until
/// the registration drops. `id` is unique to the process.
pub(super) fn register(
    dir: &Path,
    id: &str,
    record: &ServerRecord,
) -> anyhow::Result<Registration> {
    Registration::register(&dir.join(SERVERS), id, record)
}

/// The records of the servers running now in `dir`, `<rho home>/mcp-serve`,
/// oldest first. Changes nothing.
pub(crate) fn running(dir: &Path) -> anyhow::Result<Vec<ServerRecord>> {
    Ok(survey(dir)?.0)
}

/// [`running`], and how many more run, or may, whose record or lock does not
/// read, which the log says.
fn survey(dir: &Path) -> anyhow::Result<(Vec<ServerRecord>, usize)> {
    let mut running = Vec::new();
    let mut unread = 0;
    for Running { path, record } in running_records::running(&dir.join(SERVERS))? {
        match record {
            Ok(record) => running.push(record),
            Err(error) => {
                tracing::warn!(path = %path.display(), error = %format!("{error:#}"), "could not read an MCP server record");
                unread += 1;
            }
        }
    }
    running.sort_by_key(|record: &ServerRecord| (record.started_at, record.pid));
    Ok((running, unread))
}

/// An HTTP server that runs now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunningHttp {
    pub(crate) url: String,
    pub(crate) pid: u32,
    /// The store it reads its tokens from, which whatever changes them must
    /// write to. `None` where its record does not say, as an earlier rho's,
    /// or names one this rho does not know.
    pub(crate) credential_store: Option<CredentialStoreBackend>,
}

/// The HTTP servers running now, as far as they say so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunningHttpServers {
    /// Oldest first: one for each address of the daemon's own, whose pid is
    /// the daemon's, and each `rho mcp serve --http`.
    pub(crate) servers: Vec<RunningHttp>,
    /// How many more servers run, or may, whose record does not read.
    pub(crate) unread: usize,
}

/// The HTTP servers running now in `dir`, `<rho home>/mcp-serve`. One can
/// still accept a token and be in neither count: one that could not record
/// itself, or that restarts just now. So this says where a new token opens
/// something, but never that a revoked one is refused everywhere. Changes
/// nothing. Blocking.
pub(crate) fn running_http(dir: &Path) -> anyhow::Result<RunningHttpServers> {
    let (running, unread) = survey(dir)?;
    let http = running
        .into_iter()
        .filter_map(|server| match server.transport {
            RecordedTransport::Stdio => None,
            RecordedTransport::Http {
                url,
                credential_store,
            } => Some(RunningHttp {
                url,
                pid: server.pid,
                credential_store: credential_store
                    .and_then(|store| CredentialStoreBackend::parse(&store).ok()),
            }),
        });
    Ok(RunningHttpServers {
        servers: http.collect(),
        unread,
    })
}

#[cfg(test)]
#[path = "record_tests.rs"]
mod tests;
