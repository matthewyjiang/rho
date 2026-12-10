//! Locate `devin` and build the `devin acp --cloud` command line.

use rho_providers::auth::browser::BrowserAvailability;

use crate::{
    cli_runtime::CliExecutable,
    session_environment::{Ambient, PathOwner},
};

pub(crate) const DEVIN_PROGRAM: &str = "devin";

/// The Devin CLI's ACP server for Devin Cloud: a relay to a cloud session,
/// which speaks ACP v2 and supports `session/resume`. Plain `devin acp`
/// runs a local agent on v1 with no `session/resume`, which a session's
/// later turns need.
pub(crate) const SERVER_ARGS: &[&str] = &["acp", "--cloud"];

/// How `devin auth login` signs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoginFlow {
    /// The CLI opens a browser and takes the sign-in from a localhost
    /// redirect.
    Browser,
    /// The person pastes a token the sign-in page shows: the CLI's flow for
    /// a machine whose localhost the browser cannot reach, as over SSH.
    PastedToken,
}

impl LoginFlow {
    /// The flow where a browser is `availability`: a pasted token wherever
    /// no browser window can appear.
    pub(crate) fn where_browser_is(availability: BrowserAvailability) -> Self {
        match availability {
            BrowserAvailability::Graphical => Self::Browser,
            BrowserAvailability::Headless => Self::PastedToken,
        }
    }

    /// `devin`'s arguments for this flow.
    pub(crate) fn args(self) -> &'static [&'static str] {
        match self {
            Self::Browser => &["auth", "login"],
            Self::PastedToken => &["auth", "login", "--force-manual-token-flow"],
        }
    }

    /// The command line of this flow, as a person reads it.
    pub(crate) fn command_line(self) -> &'static str {
        match self {
            Self::Browser => "devin auth login",
            Self::PastedToken => "devin auth login --force-manual-token-flow",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DevinExecutableError {
    /// `devin` is not on the `PATH` `searched`.
    #[error("devin: {DEVIN_PROGRAM} not found on {searched}; install the Devin CLI")]
    BinaryMissing { searched: PathOwner },
}

/// Locate `devin` on the `PATH` of `environment`, the one it will run in.
pub(crate) fn resolve(environment: &Ambient) -> Result<CliExecutable, DevinExecutableError> {
    CliExecutable::resolve_in(DEVIN_PROGRAM, environment.path().as_deref()).ok_or(
        DevinExecutableError::BinaryMissing {
            searched: environment.path_owner(),
        },
    )
}
