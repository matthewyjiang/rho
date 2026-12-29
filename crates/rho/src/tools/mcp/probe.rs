//! `rho/mcp/probe`: one server started as a session starts it, its tools
//! listed, then stopped, so a settings form can test a server before saving
//! it. The start is a session's own (`connect_server_bounded`), with a stdio
//! server's process watched, so a failure can say how it exited and what it
//! wrote to its standard error.
//!
//! A probe changes no stored secret: its secrets are read through a store
//! that refuses writes, and a draft that logs in elsewhere than its saved
//! entry starts with an empty token store of its own
//! ([`super::probe_stores`]). A saved server's OAuth refresh is saved, as a
//! session's is: a rotated refresh token thrown away would end its login.
//! The values a server starts with are kept out of what the probe returns
//! ([`super::probe_redaction`]): its stored or typed-in secrets, the `env`
//! or `headers` its config holds, and those its `env_from_env` or
//! `headers_from_env` read.

use std::{collections::BTreeMap, sync::Arc};

use rho_protocol::{McpProbeOutcome, McpProbeResponse, McpToolInfo};
use rho_providers::credentials::CredentialStore;
use rmcp::service::ClientInitializeError;

use super::{
    probe_redaction::{Origin, Served},
    probe_stores::{ScratchTokens, UnsavedFirst},
    session::{self, ConnectResult, McpStdioStartFailed, MCP_SERVER_STARTUP_BUDGET},
    stdio_watch::{McpStdio, McpStdioReport, McpStdioWatch},
    McpSessionOptions,
};
use crate::config::mcp::{McpServerConfig, McpTransport};
use crate::credential_store::UntrackedCredentialStore;
use rho_other_agents::ambient::Ambient;

/// Where a probe reads a server's secrets and OAuth tokens from.
pub(crate) struct McpProbeSecrets {
    /// Values a settings form holds for secrets the server reads, by name,
    /// not stored. They win over stored ones.
    pub(crate) unsaved: BTreeMap<String, String>,
    pub(crate) stored: McpProbeStoredSecrets,
    pub(crate) tokens: McpProbeTokens,
}

/// Whether a probe reads the server's stored secrets.
pub(crate) enum McpProbeStoredSecrets {
    /// Those this daemon stores under the server's identity.
    Read,
    /// None: the server has no name yet.
    Skip,
}

/// What becomes of the OAuth tokens a probe's start reads and writes.
pub(crate) enum McpProbeTokens {
    /// The daemon's own, as a session's start uses them: the saved server
    /// probed as saved.
    Saved,
    /// None to start with, and its writes thrown away: a draft that logs in
    /// elsewhere than its saved entry, which must neither send the saved
    /// tokens to its address nor clear or replace them, or one not named.
    Scratch,
}

/// Starts `server` as `identity` under `options`, reading its secrets as
/// `secrets` says, lists its tools, and stops it. Bounded by the startup
/// budget a session's servers get, plus the bounded close and exit waits
/// that follow.
pub(crate) async fn probe(
    identity: &str,
    server: &McpServerConfig,
    options: McpSessionOptions,
    secrets: McpProbeSecrets,
) -> McpProbeResponse {
    let served = Served::default();
    for value in given_values(&server.transport, &options.environment.current()) {
        served.hide(&value, Origin::Config);
    }
    let saved = match secrets.stored {
        McpProbeStoredSecrets::Read => {
            let store: Arc<dyn CredentialStore> = Arc::new(UntrackedCredentialStore);
            Some(store)
        }
        McpProbeStoredSecrets::Skip => None,
    };
    let options = options.with_secret_store(Arc::new(UnsavedFirst::new(
        identity,
        secrets.unsaved,
        saved,
        served.clone(),
    )));
    let options = match secrets.tokens {
        McpProbeTokens::Saved => options,
        McpProbeTokens::Scratch => {
            let tokens = Arc::new(ScratchTokens::new(options.oauth_tokens()));
            options.with_oauth_token_store(tokens)
        }
    };
    let watch = McpStdioWatch::default();
    let started = tokio::time::Instant::now();
    let result = session::connect_server_bounded(
        identity,
        server,
        &options,
        &McpStdio::Watched(watch.clone()),
    )
    .await;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let outcome = match result {
        ConnectResult::Ready(connected) => {
            // A server may echo a value it started with in what it says
            // about itself.
            let (server_name, server_version) = connected
                .session
                .peer_info()
                .and_then(|info| info.server_info.clone())
                .map(|server| {
                    (
                        Some(served.redact(&server.name)),
                        Some(served.redact(&server.version)),
                    )
                })
                .unwrap_or_default();
            let tools: Vec<_> = connected
                .discovered
                .definitions
                .iter()
                .map(|(name, definition)| {
                    McpToolInfo::new(
                        served.redact(name),
                        /*read_only*/ Some(server.tools.only_reads(name)),
                        /*read_only_hint*/ definition.read_only_hint,
                    )
                })
                .collect();
            session::close_session(connected.session).await;
            watch.finish().await;
            return McpProbeResponse::new(McpProbeOutcome::Connected {
                server_name,
                server_version,
                tools: tools.iter().map(|tool| tool.name.clone()).collect(),
                elapsed_ms,
            })
            .with_tools(tools);
        }
        ConnectResult::NeedsSecrets { missing } => McpProbeOutcome::NeedsSecret { missing },
        ConnectResult::NeedsLogin { error } => McpProbeOutcome::NeedsLogin {
            error: one_line(&served.redact(&error.to_string())),
        },
        ConnectResult::TimedOut => McpProbeOutcome::TimedOut {
            limit_secs: MCP_SERVER_STARTUP_BUDGET.as_secs(),
            stderr_tail: stderr_tail(&watch.finish().await, &served),
        },
        ConnectResult::Failed { error } => failed(&error, &watch, &served).await,
    };
    McpProbeResponse::new(outcome)
}

/// What a start that failed with `error` tells a person. The error decides
/// the kind: a program that could not start, one that ended its side of the
/// connection (closed it, or a write to it failed) before it answered, and
/// so exited on its own, or anything
/// else, which keeps the error. Rho closes a server's input when a start
/// fails later, and a server exits cleanly then, so an exit says nothing on
/// its own.
async fn failed(error: &anyhow::Error, watch: &McpStdioWatch, served: &Served) -> McpProbeOutcome {
    // Redacted before it is put on one line, which could change a value's
    // spacing so it no longer matches.
    let text = |text: String| one_line(&served.redact(&text));
    if let Some(start) = error.downcast_ref::<McpStdioStartFailed>() {
        return McpProbeOutcome::SpawnFailed {
            error: text(start.detail()),
        };
    }
    let error_text = text(format!("{error:#}"));
    let process = watch.finish().await;
    let stderr_tail = stderr_tail(&process, served);
    let ended_first = matches!(
        error.downcast_ref::<ClientInitializeError>(),
        Some(
            ClientInitializeError::ConnectionClosed(_)
                | ClientInitializeError::TransportError { .. }
        )
    );
    match process.exit {
        Some(status) if ended_first => McpProbeOutcome::Exited {
            exit_code: status.code(),
            stderr_tail,
        },
        Some(_) | None => McpProbeOutcome::Failed {
            error: error_text,
            stderr_tail,
        },
    }
}

/// What `process` wrote to its standard error, as the probe returns it.
fn stderr_tail(process: &McpStdioReport, served: &Served) -> Option<String> {
    served.tail_text(&process.stderr, process.stderr_cut)
}

/// The values a server with `transport` is given besides its stored
/// secrets: its `env` or `headers`, the saved values a draft keeps among
/// them, and those its `env_from_env` or `headers_from_env` read from
/// `environment`.
fn given_values(transport: &McpTransport, environment: &Ambient) -> Vec<String> {
    transport
        .literal_values()
        .values()
        .cloned()
        .chain(
            transport
                .variables_read()
                .values()
                .filter_map(|variable| environment.read(variable)),
        )
        .collect()
}

/// `text` on one line, as every MCP report shows an error.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
