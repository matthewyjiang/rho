//! `rho/mcp/probe`: one server started as a session starts it, its tools
//! listed, then stopped, so a settings form can test a server before saving
//! it. The start is a session's own (`connect_server_bounded`), with a stdio
//! server's process watched, so a failure can say how it exited and what it
//! wrote to its standard error.
//!
//! A probe changes no stored secret: its secrets are read through a store
//! that refuses writes, and a draft's OAuth tokens through one that keeps
//! its writes apart ([`super::probe_stores`]). A saved server's OAuth
//! refresh is saved, as a session's is: a rotated refresh token thrown away
//! would end its login.

use std::{collections::BTreeMap, sync::Arc};

use rho_protocol::McpProbeOutcome;
use rho_providers::credentials::CredentialStore;
use rmcp::service::ClientInitializeError;

use super::{
    config::McpServerConfig,
    oauth::McpLoginRequired,
    probe_stores::{ScratchWrites, Served, UnsavedFirst},
    session::{self, ConnectResult, McpStdioStartFailed, MCP_SERVER_STARTUP_BUDGET},
    stdio_watch::{McpStdio, McpStdioWatch},
    McpSessionOptions,
};
use crate::credential_store::UntrackedCredentialStore;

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
    /// Read from the daemon's store, written apart and thrown away: a draft
    /// that may point at another authorization server, whose start would
    /// otherwise clear or replace the saved server's login.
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
) -> McpProbeOutcome {
    let served = Served::default();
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
            let tokens = Arc::new(ScratchWrites::new(options.oauth_tokens()));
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
            let (server_name, server_version) = connected
                .session
                .peer_info()
                .and_then(|info| info.server_info.clone())
                .map(|server| (Some(server.name), Some(server.version)))
                .unwrap_or_default();
            let tools = connected
                .discovered
                .definitions
                .iter()
                .map(|(name, _)| name.clone())
                .collect();
            session::close_session(connected.session).await;
            watch.finish().await;
            McpProbeOutcome::Connected {
                server_name,
                server_version,
                tools,
                elapsed_ms,
            }
        }
        ConnectResult::NeedsSecrets { missing } => McpProbeOutcome::NeedsSecret { missing },
        ConnectResult::TimedOut => McpProbeOutcome::TimedOut {
            limit_secs: MCP_SERVER_STARTUP_BUDGET.as_secs(),
            stderr_tail: watch.finish().await.stderr_tail,
        },
        ConnectResult::Failed { error } => failed(&error, &watch).await,
    };
    redacted(outcome, &served)
}

/// What a start that failed with `error` tells a person. The error decides
/// the kind: a program that could not start, one that ended its side of the
/// connection (closed it, or a write to it failed) before it answered, and
/// so exited on its own, or anything
/// else, which keeps the error. Rho closes a server's input when a start
/// fails later, and a server exits cleanly then, so an exit says nothing on
/// its own.
async fn failed(error: &anyhow::Error, watch: &McpStdioWatch) -> McpProbeOutcome {
    if let Some(start) = error.downcast_ref::<McpStdioStartFailed>() {
        return McpProbeOutcome::SpawnFailed {
            error: one_line(&start.detail()),
        };
    }
    let error_text = one_line(&format!("{error:#}"));
    if error.downcast_ref::<McpLoginRequired>().is_some() {
        return McpProbeOutcome::NeedsLogin { error: error_text };
    }
    let process = watch.finish().await;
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
            stderr_tail: process.stderr_tail,
        },
        Some(_) | None => McpProbeOutcome::Failed {
            error: error_text,
            stderr_tail: process.stderr_tail,
        },
    }
}

/// `outcome` with every secret value the probe read replaced, since a
/// server may write one to its standard error or an error may quote it.
fn redacted(outcome: McpProbeOutcome, served: &Served) -> McpProbeOutcome {
    let text = |text: String| served.redact(&text);
    let tail = |tail: Option<String>| tail.map(text);
    match outcome {
        McpProbeOutcome::NeedsLogin { error } => McpProbeOutcome::NeedsLogin { error: text(error) },
        McpProbeOutcome::SpawnFailed { error } => {
            McpProbeOutcome::SpawnFailed { error: text(error) }
        }
        McpProbeOutcome::Exited {
            exit_code,
            stderr_tail,
        } => McpProbeOutcome::Exited {
            exit_code,
            stderr_tail: tail(stderr_tail),
        },
        McpProbeOutcome::Failed { error, stderr_tail } => McpProbeOutcome::Failed {
            error: text(error),
            stderr_tail: tail(stderr_tail),
        },
        McpProbeOutcome::TimedOut {
            limit_secs,
            stderr_tail,
        } => McpProbeOutcome::TimedOut {
            limit_secs,
            stderr_tail: tail(stderr_tail),
        },
        // Connected and NeedsSecret quote nothing a server wrote.
        outcome => outcome,
    }
}

/// `text` on one line, as every MCP report shows an error.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
