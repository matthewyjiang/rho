//! Logging of interactive and CLI runs.
//!
//! They log only when `RHO_LOG` is set to an env-filter (for example
//! `rho=info` or `rho=debug,rho::mcp=trace`), printing to stderr, or to the
//! daemon's log where stderr is the screen the terminal UI draws on.

use std::io::IsTerminal;

use anyhow::Context as _;

use crate::cli::Cli;
use rho_daemon::logging::{install, LogSink};
use rho_daemon_link::daemon::DaemonPaths;

/// Install a subscriber for `cli` when `RHO_LOG` is set and non-empty.
///
/// Safe to call more than once: later installs are ignored. Tests should pass
/// the filter explicitly rather than mutating process environment.
pub(super) fn install_from_env(cli: &Cli) {
    let filter = std::env::var("RHO_LOG").ok();
    if let Some(filter) = filter
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let sink = if cli.draws_screen()
            && std::io::stdout().is_terminal()
            && std::io::stderr().is_terminal()
        {
            // A line on stderr would overwrite what the UI drew.
            let opened = DaemonPaths::of_this_process().and_then(|paths| {
                let path = paths.log_file.display();
                let file = paths.open_log_file().with_context(|| path.to_string())?;
                eprintln!("RHO_LOG: logging to {path}");
                Ok(file)
            });
            match opened {
                Ok(file) => LogSink::File(file),
                Err(error) => {
                    eprintln!("could not open the log for RHO_LOG: {error:#}");
                    return;
                }
            }
        } else {
            LogSink::Terminal
        };
        install(filter, sink);
    }
}
