//! The clock the keep-warm schedule runs on.

use std::time::Instant;

/// Now, on the runtime's clock. In a debug build started with
/// `RHO_TUI_TEST_CACHE_WARM_CLOCK`, now on the clock a PTY scenario steps.
pub(super) fn now() -> Instant {
    #[cfg(debug_assertions)]
    if let Some(now) = stepped::now() {
        return now;
    }
    tokio::time::Instant::now().into_std()
}

/// A clock that stands still until a scenario steps it, so a cache lifetime
/// of minutes passes at once and never on its own.
#[cfg(debug_assertions)]
mod stepped {
    use std::{
        io::ErrorKind,
        path::{Path, PathBuf},
        sync::OnceLock,
        time::{Duration, Instant},
    };

    /// Names the file, in the scenario's workspace, that holds the whole
    /// seconds the clock has been stepped by; no file yet is zero. The
    /// scenario replaces it by rename, so a read never sees half a number.
    const CLOCK_ENV: &str = "RHO_TUI_TEST_CACHE_WARM_CLOCK";

    /// Names the scenario's workspace (see `rho-providers`'
    /// `tui_fixture/release.rs`): the daemon's own directory is `/`.
    const WORKSPACE_ENV: &str = "RHO_TUI_FIXTURE_WORKSPACE";

    pub(super) fn now() -> Option<Instant> {
        static START: OnceLock<Instant> = OnceLock::new();
        let file = std::env::var_os(CLOCK_ENV)?;
        let workspace = std::env::var_os(WORKSPACE_ENV).map_or_else(PathBuf::new, PathBuf::from);
        Some(*START.get_or_init(Instant::now) + elapsed(&workspace.join(file)))
    }

    fn elapsed(file: &Path) -> Duration {
        match std::fs::read_to_string(file) {
            Ok(seconds) => Duration::from_secs(
                seconds
                    .parse()
                    .unwrap_or_else(|error| panic!("{CLOCK_ENV} holds {seconds:?}: {error}")),
            ),
            Err(error) if error.kind() == ErrorKind::NotFound => Duration::ZERO,
            Err(error) => panic!("could not read {CLOCK_ENV} {}: {error}", file.display()),
        }
    }
}
