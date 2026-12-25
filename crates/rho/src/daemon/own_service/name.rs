//! Which rho home may have rho's own service, and under which name.
//!
//! A user has one service, so only their normal rho home has it: `.rho` in
//! the home the account database names. `$HOME` does not decide, since a
//! sandbox that changes it still reaches the user's real service manager,
//! which is found by uid.

use std::path::{Path, PathBuf};

use crate::daemon::DaemonPaths;

/// Names the service of a debug build, which has none without it. A test
/// that needs a real service manager sets a name of its own here, starting
/// with [`TEST_NAME_PREFIX`], so no test ever changes the user's service.
#[cfg(debug_assertions)]
pub(in crate::daemon) const TEST_NAME_VARIABLE: &str = "RHO_TEST_SERVICE";

#[cfg(debug_assertions)]
const TEST_NAME_PREFIX: &str = "rho-test-";

/// What each service manager calls rho's own service. Holding one means
/// this process may change that service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ServiceName {
    /// The systemd user unit.
    pub(crate) unit: String,
    /// The launchd label.
    pub(crate) label: String,
    /// The scheduled task, in [`crate::daemon::TASK_FOLDER`].
    pub(crate) task: String,
}

/// Why this process may not have or change rho's own service.
#[derive(Debug, thiserror::Error)]
pub(crate) enum NoService {
    #[error("it only works with ~/.rho")]
    OtherHome,
    #[error("{0:#}")]
    NoAccount(anyhow::Error),
    #[error("{0}")]
    NoManager(&'static str),
    #[cfg(debug_assertions)]
    #[error("a debug build needs a name starting with {TEST_NAME_PREFIX} in {TEST_NAME_VARIABLE}")]
    DebugBuild,
}

impl ServiceName {
    /// The name of the service for the rho home of `paths`.
    pub(crate) fn of(paths: &DaemonPaths) -> Result<Self, NoService> {
        #[cfg(debug_assertions)]
        {
            let _ = paths;
            Self::for_test(std::env::var(TEST_NAME_VARIABLE).ok().as_deref())
        }
        #[cfg(not(debug_assertions))]
        Self::for_home(&paths.home, crate::daemon::platform::account_home())
    }

    /// The user's own service, when `rho_home`, a canonical path, is the
    /// normal one of the account whose home is `account_home`.
    #[cfg_attr(debug_assertions, allow(dead_code))]
    fn for_home(rho_home: &Path, account_home: anyhow::Result<PathBuf>) -> Result<Self, NoService> {
        let normal = account_home.map_err(NoService::NoAccount)?.join(".rho");
        // A normal home that does not exist is not `rho_home`, which does.
        if normal.canonicalize().is_ok_and(|normal| normal == rho_home) {
            Ok(Self {
                unit: "rho.service".to_owned(),
                label: "dev.rho".to_owned(),
                task: "rho".to_owned(),
            })
        } else {
            Err(NoService::OtherHome)
        }
    }

    #[cfg(debug_assertions)]
    fn for_test(name: Option<&str>) -> Result<Self, NoService> {
        let name = name
            .filter(|name| {
                name.strip_prefix(TEST_NAME_PREFIX).is_some_and(|rest| {
                    !rest.is_empty()
                        && rest
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                })
            })
            .ok_or(NoService::DebugBuild)?;
        Ok(Self {
            unit: format!("{name}.service"),
            label: name.to_owned(),
            task: name.to_owned(),
        })
    }
}

#[cfg(test)]
#[path = "name_tests.rs"]
mod tests;
