//! `rho forge`: help for people who connect a forge to rho.

use clap::Subcommand;

#[derive(Subcommand, Clone, Debug)]
pub enum ForgeCommand {
    /// Check a forge adapter against a pull request, and name every field
    /// that doesn't match the format.
    ///
    /// Runs the command as the daemon would: from your home folder, without a
    /// shell, with the base variables and those that `env_from_env` names
    /// under the host in config.toml. It runs `describe`, then each verb that
    /// lists. It never runs `act`, which would change the pull request. Exits
    /// 1 when anything is wrong.
    Check {
        /// The pull request's URL, on the forge the adapter connects.
        #[arg(value_name = "PULL REQUEST URL")]
        pull_request: String,
        /// Give the adapter this variable from your login environment, as
        /// `env_from_env` does: NAME, or NAME=SOURCE to read it from SOURCE.
        /// May be repeated.
        #[arg(long = "env", value_name = "NAME[=SOURCE]")]
        env: Vec<String>,
        /// The adapter and its arguments, as `command` in config.toml lists
        /// them.
        #[arg(last = true, required = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
}
