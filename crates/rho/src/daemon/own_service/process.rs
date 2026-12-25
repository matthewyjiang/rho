//! Whether this process is the one the service manager keeps running.

use std::{process::Command, sync::OnceLock, time::SystemTime};

/// Set to `1` in the service's definition, and nowhere else.
const VARIABLE: &str = "RHO_SERVICE";

static IN_SERVICE: OnceLock<bool> = OnceLock::new();
static STARTED: OnceLock<SystemTime> = OnceLock::new();

/// Takes [`VARIABLE`] out of this process's environment, so nothing it
/// starts passes for the service. Call it before any other thread runs, as
/// changing the environment beside a thread that reads it is not safe.
pub fn take_service_variable() {
    let _ = STARTED.set(SystemTime::now());
    let set = std::env::var_os(VARIABLE).is_some_and(|value| value == "1");
    std::env::remove_var(VARIABLE);
    let _ = IN_SERVICE.set(set);
}

/// Whether the service manager started this process, or the daemon this one
/// restarted from.
pub(crate) fn in_service() -> bool {
    IN_SERVICE.get().copied().unwrap_or(false)
}

/// When this process started, as [`take_service_variable`] ran.
pub(super) fn started() -> SystemTime {
    *STARTED.get_or_init(SystemTime::now)
}

/// Has `command`, which runs the daemon in this process's place, know it is
/// the service's where this process is.
pub(in crate::daemon) fn pass_on(command: &mut Command) {
    if in_service() {
        command.env(VARIABLE, "1");
    }
}

/// The variable as the service's definition sets it.
pub(super) fn assignment() -> (String, String) {
    (VARIABLE.to_owned(), "1".to_owned())
}
