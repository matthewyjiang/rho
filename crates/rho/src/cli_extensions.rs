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
        /// Extension name, such as `rtk`. Use `user/rtk` or `project/rtk` when both exist.
        #[arg(value_name = "NAME")]
        id: String,
    },
    /// Review an extension's permissions and enable it.
    Enable {
        /// Extension name, such as `rtk`. Use `user/rtk` or `project/rtk` when both exist.
        #[arg(value_name = "NAME")]
        id: String,
        /// Show permissions and skip confirmation. Required without a terminal.
        #[arg(long)]
        yes: bool,
    },
    /// Disable an extension without deleting its files.
    Disable {
        /// Extension name, such as `rtk`. Use `user/rtk` or `project/rtk` when both exist.
        #[arg(value_name = "NAME")]
        id: String,
    },
}
