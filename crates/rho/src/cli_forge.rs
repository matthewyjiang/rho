//! `rho forge`: help for people who connect a Git host to rho.

use std::path::PathBuf;

use clap::Subcommand;

#[derive(Subcommand, Clone, Debug)]
pub enum ForgeCommand {
    /// Check a Git host extension against a pull request, and name every
    /// field that doesn't match the format.
    ///
    /// Calls the script the same way the daemon does, even while it is turned
    /// off. Never runs `act`, so nothing on the pull request is changed. Exits
    /// with status 1 if any check fails.
    Check {
        /// Pull request URL, or a link or ID that the extension's `resolve`
        /// function handles.
        #[arg(value_name = "PULL REQUEST")]
        pull_request: String,
        /// The Git host. Needed when the pull request isn't given by a URL on
        /// that host.
        #[arg(long)]
        host: Option<String>,
        /// The extension's `.star` file.
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },
}
