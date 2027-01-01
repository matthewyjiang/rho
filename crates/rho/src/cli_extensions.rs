use clap::Subcommand;

#[derive(Subcommand, Clone, Debug)]
pub enum ExtensionsCommand {
    /// Try an extension on a sample command without running programs or writing logs.
    Check {
        /// Starlark file to check. It doesn't need to be installed or enabled.
        file: std::path::PathBuf,
        /// Sample command, never run.
        #[arg(long)]
        command: String,
        /// Show how the extension handles a failed command.
        #[arg(long)]
        failed: bool,
    },
    /// List user and project extensions with their permissions.
    List,
    /// Show an extension's location, permissions and status without running it.
    Inspect {
        /// Extension ID from `rho extensions list`, such as `user/rtk`.
        id: String,
    },
    /// Review an extension's permissions and enable it.
    Enable {
        /// Extension ID from `rho extensions list`, such as `user/rtk`.
        id: String,
        /// Show permissions and skip confirmation. Required without a terminal.
        #[arg(long)]
        yes: bool,
    },
    /// Disable an extension without deleting its files.
    Disable {
        /// Extension ID from `rho extensions list`, such as `user/rtk`.
        id: String,
    },
}
