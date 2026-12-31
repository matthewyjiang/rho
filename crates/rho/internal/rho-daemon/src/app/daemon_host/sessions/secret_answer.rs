//! A person's answer to a secret ask: the daemon gives the value to the
//! session's commands' environment (`request_secret`), then tells the turn
//! only that it did, so the value never reaches the session's model, its
//! transcript, its hooks, or other clients.

use std::sync::Arc;

use rho_protocol::{AskFingerprint, ErrorCode, InputRequestId, RpcError, SecretValue};
use zeroize::Zeroizing;

use super::{inputs::invalid, LoadedSession};
use rho_sessions::tools::request_secret::SecretTarget;

/// Gives `value` to secret ask `request`'s target. The request stays open
/// while the value is put there and is answered once it is. An empty value,
/// or a request that is not an open secret ask, leaves the request as it
/// was. A target that refuses the value fails the answer and leaves the
/// request open, so the person may give it again or decline. An answer
/// that echoes `fingerprint` is checked before anything is stored.
pub(super) fn answer(
    session: &Arc<LoadedSession>,
    request: InputRequestId,
    fingerprint: Option<&AskFingerprint>,
    value: SecretValue,
) -> Result<(), RpcError> {
    if value.expose().is_empty() {
        return Err(invalid("a secret must not be empty"));
    }
    let SecretTarget { name, turn } =
        session.change_inputs(|inputs| inputs.begin_secret(request, fingerprint))?;
    let given = session
        .environment
        .give_secret(name, Zeroizing::new(value.expose().to_owned()), turn)
        .map_err(|refused| RpcError::new(ErrorCode::InvalidParams, refused.to_string()));
    session.change_inputs(|inputs| {
        // The turn is the person's before it has their answer. One that
        // withdrew the ask meanwhile takes none.
        if let Some(asker) = inputs.end_secret(request, given.is_ok()) {
            session
                .jobs
                .person_joined(&session.job, asker.answer_waits_for());
        }
    });
    given
}
