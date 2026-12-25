//! The rows of `rho daemon status` on the old servers that still run.

use rho_protocol::{OldServiceState, OldServices};

/// The rows, each on a line of its own.
pub(crate) fn rows(old: Option<&OldServices>) -> String {
    let services = old.into_iter().flat_map(|old| &old.services);
    let left = services.filter_map(|service| match &service.state {
        OldServiceState::Left { reason, .. } => Some((&service.name, reason)),
        // Moved, or a state this rho does not know.
        _ => None,
    });
    left.enumerate()
        .map(|(at, (name, reason))| {
            let label = if at == 0 { "old service" } else { "" };
            format!("\n  {label:<12} {name}: {reason}")
        })
        .collect()
}
