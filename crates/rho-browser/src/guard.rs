//! Checks every page the browser loads, in every tab and frame, before its
//! request is sent: each typed URL, each redirect hop, each history step and
//! each link a page follows, including into a popup or a nested frame.
//!
//! Requests are paused with `Fetch.enable` at the browser's level, not each
//! tab's: a tab's own interception misses popups, and under site isolation
//! a cross-site frame nested in another frame, both of which the browser
//! level sees (chrome-headless-shell 158, checked with and without
//! `--site-per-process`). Only documents are paused, so a page's images,
//! scripts and fetches go ahead without a round trip each.

use crate::cdp::fetch::{
    ContinueRequest, Enable, ErrorReason, FailRequest, RequestPattern, RequestPaused, RequestStage,
    ResourceType,
};
use crate::{CdpError, Connection, StreamEnd};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// Decides whether the browser may load a page or frame at a URL: `Err`
/// with the reason refuses it, and the load fails with
/// `net::ERR_BLOCKED_BY_CLIENT`.
pub type NavigationCheck =
    Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>> + Send + Sync>;

/// Has `connection`'s browser pause every page and frame load until `check`
/// allows it. Each check runs on its own, so one slow DNS lookup holds up
/// only its own load. Call it before the browser loads anything.
pub async fn install(connection: &Connection, check: NavigationCheck) -> Result<(), CdpError> {
    let mut events = connection.events();
    connection
        .call(&Enable {
            patterns: vec![RequestPattern {
                url_pattern: "*".to_owned(),
                resource_type: ResourceType::Document,
                request_stage: RequestStage::Request,
            }],
        })
        .await?;
    let connection = connection.clone();
    tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    let Some(Ok(paused)) = event.parse::<RequestPaused>() else {
                        continue;
                    };
                    tokio::spawn(answer(connection.clone(), Arc::clone(&check), paused));
                }
                // A request among the events missed stays paused, and its
                // load ends at its caller's limit.
                Err(StreamEnd::Lagged) => events = connection.events(),
                Err(StreamEnd::Closed) => return,
            }
        }
    });
    Ok(())
}

async fn answer(connection: Connection, check: NavigationCheck, paused: RequestPaused) {
    let request_id = paused.request_id;
    // A browser that closed meanwhile has no request to answer.
    let _ = match check(paused.request.url.clone()).await {
        Ok(()) => connection.call(&ContinueRequest { request_id }).await,
        Err(reason) => {
            tracing::info!(url = %paused.request.url, %reason, "refused a page load");
            connection
                .call(&FailRequest {
                    request_id,
                    error_reason: ErrorReason::BlockedByClient,
                })
                .await
        }
    };
}
