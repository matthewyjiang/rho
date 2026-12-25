//! The environment an auto-started daemon runs with (#1779).
//!
//! A daemon outlives the client that starts it and serves every later one,
//! so it must not take that client's identity: the client's hook marker,
//! session depth, project trust, credentials, or whatever else it happened
//! to export. The daemon starts from an empty environment and gets only the
//! variables allowed here, which say where its files are, how it reaches the
//! network, and how the daemon itself is set up. Everything a session needs
//! from a client arrives with that client's requests instead (see
//! [`crate::session_environment`]): its API keys, its choice of credential
//! store, and where it keeps its Ollama device key among them, so none is
//! listed here.
//!
//! A variable belongs here only when it describes the daemon or the machine,
//! the same for every client. One that could differ between two clients of
//! one daemon is a session input and travels on the wire.
//!
//! `rho daemon run` started by hand or by a service manager keeps the
//! environment it was given: whoever starts it that way chose it.

use std::ffi::OsString;

use super::platform::{is_variable, MACHINE_VARIABLES};

/// How the daemon's own requests, to providers and from web tools, reach the
/// network from this machine.
const NETWORK: &[&str] = &[
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    // Address ranges a TUN or fake-IP proxy on this machine answers from.
    "RHO_SSRF_ALLOW_RANGES",
];

/// Settings of the daemon itself, which hold for every session.
const DAEMON_SETTINGS: &[&str] = &[
    "RHO_LOG",
    "RHO_CLAUDE_AGENT_CONCURRENCY",
    "RHO_MODELS_PATH",
    // `off` stops compressing what the daemon sends (`COMPRESSION_ENV`).
    "RHO_PROTOCOL_COMPRESSION",
    // Goes with `crate::app::bot::is_on`.
    "RHO_UNRELEASED_BOT",
    "RUST_BACKTRACE",
];

/// The fixture providers a test suite's daemon answers with. Release builds
/// compile no fixture, and pass none of these.
#[cfg(debug_assertions)]
const FIXTURE_PREFIXES: &[&str] = &["RHO_AUTOMATION_TEST_", "RHO_TUI_TEST_", "RHO_TUI_FIXTURE_"];

#[cfg(not(debug_assertions))]
const FIXTURE_PREFIXES: &[&str] = &[];

/// What a test sandbox tells the daemon its clients start: the test that
/// owns it ([`super::test_owner`]), and the name of the service it may have
/// ([`super::own_service`]). Release builds pass none.
#[cfg(debug_assertions)]
const TEST_HARNESS: &[&str] = &[
    super::test_owner::VARIABLE,
    super::own_service::TEST_NAME_VARIABLE,
];
#[cfg(not(debug_assertions))]
const TEST_HARNESS: &[&str] = &[];

/// Whether an auto-started daemon keeps variable `name` of the client that
/// starts it.
fn is_allowed(name: &str) -> bool {
    [MACHINE_VARIABLES, NETWORK, DAEMON_SETTINGS, TEST_HARNESS]
        .iter()
        .any(|names| names.iter().any(|listed| is_variable(name, listed)))
        || FIXTURE_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// What a variable the daemon reads from its own environment describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VariableKind {
    /// Where the daemon's files are, who it runs as, and its locale.
    Machine,
    /// How the daemon's own requests reach the network.
    Network,
    /// A setting of the daemon itself.
    Setting,
}

/// The allowed variables, fixture ones aside, whose values differ between
/// `daemon`, a running daemon's environment, and `client`, a lookup in the
/// environment of the client asking. One side lacking a variable the other
/// has differs too. `rho doctor` reports them: a value set where the client
/// runs reaches only a daemon started from there.
pub(crate) fn differing_variables(
    daemon: &[(OsString, OsString)],
    client: impl Fn(&str) -> Option<OsString>,
) -> Vec<(&'static str, VariableKind)> {
    let of_daemon = |name: &str| {
        daemon
            .iter()
            .find(|(variable, _)| {
                variable
                    .to_str()
                    .is_some_and(|variable| is_variable(variable, name))
            })
            .map(|(_, value)| value)
    };
    [
        (MACHINE_VARIABLES, VariableKind::Machine),
        (NETWORK, VariableKind::Network),
        (DAEMON_SETTINGS, VariableKind::Setting),
    ]
    .into_iter()
    .flat_map(|(names, kind)| names.iter().map(move |name| (*name, kind)))
    .filter(|(name, _)| of_daemon(name) != client(name).as_ref())
    .collect()
}

/// The environment an auto-started daemon runs with: the allowed variables
/// of `inherited`, the environment of the client starting it. A variable
/// whose name is not UTF-8 is not one of them.
pub(super) fn daemon_environment(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    inherited
        .into_iter()
        .filter(|(name, _)| name.to_str().is_some_and(is_allowed))
        .collect()
}

/// The variables of [`daemon_environment`] that only a test sandbox sets,
/// for a service whose manager gives it the user's own environment.
pub(super) fn test_environment(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    inherited
        .into_iter()
        .filter(|(name, _)| {
            name.to_str()
                .is_some_and(|name| TEST_HARNESS.iter().any(|listed| is_variable(name, listed)))
        })
        .collect()
}

#[cfg(test)]
#[path = "spawn_env_tests.rs"]
mod tests;
