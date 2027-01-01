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
    /// Copy an extension to ~/.rho/extensions or this project. Starts disabled.
    Add {
        /// A local path, a name from rho-extensions, owner/repo[/name], or a Git URL.
        source: String,
        /// Extension name in the repository.
        #[arg(long)]
        path: Option<String>,
        /// Git branch, tag or commit.
        #[arg(long = "ref")]
        git_ref: Option<String>,
        /// Add to this project instead of ~/.rho/extensions.
        #[arg(long)]
        project: bool,
        /// Show the review and skip confirmation.
        #[arg(long)]
        yes: bool,
    },
    /// Update one extension, or check for updates without changing anything.
    Update {
        /// Extension name. Omit it to list available updates.
        #[arg(value_name = "NAME")]
        id: Option<String>,
        /// Show the review and skip confirmation. Needs an extension name.
        #[arg(long, requires = "id")]
        yes: bool,
    },
    /// Remove an extension Rho added, keeping its settings.
    Remove {
        /// Extension name, such as `rtk`. Use `user/rtk` or `project/rtk` when both exist.
        #[arg(value_name = "NAME")]
        id: String,
        /// Show the review and skip confirmation.
        #[arg(long)]
        yes: bool,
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
