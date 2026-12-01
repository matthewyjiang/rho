//! Why a browser that will not start fails, on hosts where rho can tell.
//!
//! Call [`diagnose`] after [`Browser::launch`](crate::Browser::launch) fails
//! with [`LaunchError::Exited`](crate::LaunchError::Exited). On Linux it
//! checks the two common causes: shared libraries the executable needs but
//! the system lacks, and a kernel that keeps Chrome's sandbox from starting.

use crate::Sandbox;
use std::path::Path;

/// A reason the browser cannot start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    /// The dynamic loader cannot find these libraries, such as
    /// `libnss3.so`. On Debian and Ubuntu, `deb.deps` beside
    /// chrome-headless-shell lists the packages that provide them.
    #[error("missing shared libraries: {}", .0.join(", "))]
    MissingLibraries(Vec<String>),
    /// `kernel.apparmor_restrict_unprivileged_userns` is 1, as on Ubuntu
    /// 24.04, so Chrome's sandbox cannot create its user namespace. The
    /// browser then ends with `SIGTRAP`. An AppArmor profile that allows
    /// `userns` for the executable fixes it, as does running it without its
    /// sandbox. rho cannot see whether such a profile exists, so this is a
    /// likely cause, not a certain one.
    #[error(
        "unprivileged user namespaces are restricted \
         (kernel.apparmor_restrict_unprivileged_userns = 1), so Chrome's sandbox cannot start"
    )]
    UserNamespacesRestricted,
}

/// The problems rho can find with running `executable` on this host, with
/// Chrome's sandbox as it was launched. Empty when it finds none, and always
/// on platforms other than Linux.
pub async fn diagnose(executable: &Path, sandbox: Sandbox) -> Vec<Problem> {
    #[cfg(target_os = "linux")]
    {
        linux::diagnose(executable, sandbox).await
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (executable, sandbox);
        Vec::new()
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Problem;
    use crate::Sandbox;
    use std::path::Path;

    const USERNS_SYSCTL: &str = "/proc/sys/kernel/apparmor_restrict_unprivileged_userns";

    pub(super) async fn diagnose(executable: &Path, sandbox: Sandbox) -> Vec<Problem> {
        let mut problems = Vec::new();
        // ldd may be absent, as in a minimal container; then this check is
        // skipped rather than guessed.
        if let Ok(output) = tokio::process::Command::new("ldd")
            .arg(executable)
            .output()
            .await
        {
            let missing = missing_libraries(&String::from_utf8_lossy(&output.stdout));
            if !missing.is_empty() {
                problems.push(Problem::MissingLibraries(missing));
            }
        }
        let sandboxed = match sandbox {
            Sandbox::Enabled => true,
            Sandbox::Disabled => false,
        };
        let sysctl = tokio::fs::read_to_string(USERNS_SYSCTL).await.ok();
        if sandboxed && sysctl.is_some_and(|value| value.trim() == "1") {
            problems.push(Problem::UserNamespacesRestricted);
        }
        problems
    }

    /// The libraries `ldd` reports as `not found`.
    pub(super) fn missing_libraries(ldd_output: &str) -> Vec<String> {
        ldd_output
            .lines()
            .filter_map(|line| line.trim().strip_suffix("=> not found"))
            .map(|library| library.trim().to_owned())
            .collect()
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "diagnose_tests.rs"]
mod tests;
