//! The clock the keep-warm schedule runs on.

use std::time::{Duration, Instant};

/// Now, on the runtime's clock, ahead by the time the machine slept: a
/// provider's cache runs out meanwhile. Compare it only with another of
/// these. In a debug build started with `RHO_TUI_TEST_CACHE_WARM_CLOCK`, now
/// on the clock a PTY scenario steps.
pub(super) fn now() -> Instant {
    #[cfg(debug_assertions)]
    if let Some(now) = stepped::now() {
        return now;
    }
    tokio::time::Instant::now().into_std() + slept()
}

/// How long the machine slept since it booted, which an [`Instant`] leaves
/// out here.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn slept() -> Duration {
    #[cfg(target_os = "linux")]
    let (all, awake) = (libc::CLOCK_BOOTTIME, libc::CLOCK_MONOTONIC);
    #[cfg(target_os = "macos")]
    let (all, awake) = (libc::CLOCK_MONOTONIC_RAW, libc::CLOCK_UPTIME_RAW);
    // The clock that stands still first, so the other never reads behind it.
    let awake = read(awake);
    read(all).saturating_sub(awake)
}

/// An [`Instant`] counts sleep on Windows.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn slept() -> Duration {
    Duration::ZERO
}

/// What `clock` reads; zero, as if the machine never slept, when it can't be
/// read.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn read(clock: libc::clockid_t) -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a timespec the call may write.
    if unsafe { libc::clock_gettime(clock, &mut time) } != 0 {
        return Duration::ZERO;
    }
    Duration::new(
        time.tv_sec.try_into().unwrap_or_default(),
        time.tv_nsec.try_into().unwrap_or_default(),
    )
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
