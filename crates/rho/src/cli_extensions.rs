use clap::Subcommand;

#[derive(Subcommand, Clone, Debug)]
pub enum ExtensionsCommand {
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
