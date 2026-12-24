//! Native compact fixtures for PTY scenarios.
//!
//! Compact stays in flight until the scenario cancels it or writes a release
//! marker. Do not finish compact on a wall-clock timer; that races typing.

use rho_sdk::{
    model::{ContentBlock, ModelRequest, SemanticMessage},
    provider::{NativeCompactionFuture, NativeCompactionResponse},
    ProviderError, ProviderErrorKind, Retryability,
};

use super::release::wait_for_release_or_cancel;

/// Workspace-relative marker that releases a hanging compact fixture.
///
/// Mirrored as a literal in `crates/rho-tui-pty/src/scenarios.rs`
/// (`release_compact_fixture`). The crates cannot share a const; keep both
/// strings identical or `submit_during_compact` hangs until the STREAM timeout.
const RELEASE_MARKER: &str = ".rho-fixture-release-compact";

fn history_contains_user_text(request: &ModelRequest<'_>, needle: &str) -> bool {
    request.messages.iter().any(|message| {
        let (SemanticMessage::User(content) | SemanticMessage::BoundaryInput(content)) =
            message.semantic()
        else {
            return false;
        };
        content.iter().any(|block| match block {
            ContentBlock::Text(text) => text.contains(needle),
            ContentBlock::Image(_) | ContentBlock::ToolCall(_) => false,
        })
    })
}

/// Workspace-relative marker that releases a summary request held by
/// `fixture summary until release`. Mirrored in
/// `crates/rho-tui-pty/src/scenarios/fixture_release.rs`.
const SUMMARY_RELEASE_MARKER: &str = ".rho-fixture-release-summary";

/// A summary request, a handoff's among them, for a conversation that holds
/// one of these: `fixture summary until cancel` stays in flight until the
/// scenario cancels it, `fixture summary until release` until it writes
/// [`SUMMARY_RELEASE_MARKER`], then is answered as any summary is, and
/// `fixture summary fails` fails at once, as a provider that refuses it.
pub(super) async fn held_summary(
    request: &ModelRequest<'_>,
) -> Option<Result<rho_sdk::model::ModelResponse, ProviderError>> {
    if !super::response_scenarios::is_compaction_request(request) {
        return None;
    }
    if history_contains_user_text(request, "fixture summary until cancel") {
        request.cancellation.cancelled().await;
        return Some(Err(ProviderError::interrupted(
            "fixture provider cancelled",
        )));
    }
    if history_contains_user_text(request, "fixture summary until release") {
        return wait_for_release_or_cancel(SUMMARY_RELEASE_MARKER, &request.cancellation)
            .await
            .err()
            .map(Err);
    }
    if history_contains_user_text(request, "fixture summary fails") {
        return Some(Err(ProviderError::new(
            ProviderErrorKind::Unavailable,
            "fixture summary refused",
            Retryability::Permanent,
        )));
    }
    None
}

pub(super) fn native_compact(request: ModelRequest<'_>) -> Option<NativeCompactionFuture<'_>> {
    // Match the seed prompt anywhere in history. Compact requests can grow a
    // later empty or non-fixture user entry; last-only matching then falls
    // through to the fast summary path and races PTY waits.
    if history_contains_user_text(&request, "fixture compact until cancel") {
        return Some(Box::pin(async move {
            request.cancellation.cancelled().await;
            NativeCompactionResponse::failure(ProviderError::interrupted(
                "fixture provider cancelled",
            ))
        }));
    }
    if history_contains_user_text(&request, "fixture compact until release") {
        return Some(Box::pin(async move {
            match wait_for_release_or_cancel(RELEASE_MARKER, &request.cancellation).await {
                Ok(()) => NativeCompactionResponse::failure(ProviderError::new(
                    ProviderErrorKind::Unavailable,
                    "fixture compact released",
                    Retryability::Permanent,
                )),
                Err(error) => NativeCompactionResponse::failure(error),
            }
        }));
    }
    None
}
