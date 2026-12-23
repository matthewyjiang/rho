//! Like the links themselves, the starter's settings are available to
//! session control only in the daemon that serves them.

use std::sync::{Arc, OnceLock, Weak};

use rho_protocol::SessionId;

use super::Sessions;
use crate::permission::PermissionMode;

static STARTERS: OnceLock<Weak<Sessions>> = OnceLock::new();

pub(super) fn serve(sessions: &Arc<Sessions>) {
    let _ = STARTERS.set(Arc::downgrade(sessions));
}

/// The only part of a starter's settings that crosses a link.
pub(in crate::app) async fn child_mode(
    starter: &SessionId,
) -> Result<Option<PermissionMode>, String> {
    let sessions = STARTERS
        .get()
        .and_then(Weak::upgrade)
        .ok_or_else(|| format!("could not reach the daemon to read child settings of {starter}"))?;
    sessions
        .linked_child_mode(starter)
        .await
        .map_err(|error| error.message)
}
