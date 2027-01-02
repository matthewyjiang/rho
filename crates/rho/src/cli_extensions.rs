use clap::Subcommand;

#[derive(Subcommand, Clone, Debug)]
pub enum ExtensionsCommand {
    /// Try an extension on a sample command or tool call without running programs or writing logs.
    #[command(group(clap::ArgGroup::new("sample").required(true).args(["command", "tool"])))]
    Check {
        /// Starlark file to check. It doesn't need to be installed or enabled.
        file: std::path::PathBuf,
        /// Sample command, never run.
        #[arg(long)]
        command: Option<String>,
        /// Show how the extension handles a failed command.
        #[arg(long, requires = "command")]
        failed: bool,
        /// Call a tool defined by the extension instead of a command.
        #[arg(long)]
        tool: Option<String>,
        /// Tool arguments as JSON, such as '{"city": "Paris"}'.
        #[arg(long, requires = "tool", value_name = "JSON", value_parser = json)]
        args: Option<serde_json::Value>,
    },
    /// Copy an extension to ~/.rho/extensions. Starts disabled.
    Add {
        /// A local path, a name from rho-extensions, owner/repo[/name], or a Git URL.
        source: String,
        /// Extension name in the repository.
        #[arg(long)]
        path: Option<String>,
        /// Git branch, tag or commit.
        #[arg(long = "ref")]
        git_ref: Option<String>,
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
        /// Extension name, such as `rtk`.
        #[arg(value_name = "NAME")]
        id: String,
        /// Show the review and skip confirmation.
        #[arg(long)]
        yes: bool,
    },
    /// List your extensions and their permissions. Pass --built-in for extensions included with Rho.
    List {
        /// List extensions included with Rho instead.
        #[arg(long)]
        built_in: bool,
    },
    /// Show an extension's location, permissions and status without running it.
    Inspect {
        /// Extension name, such as `rtk`.
        #[arg(value_name = "NAME")]
        id: String,
    },
    /// Review an extension's permissions and enable it.
    Enable {
        /// Extension name, such as `rtk`.
        #[arg(value_name = "NAME")]
        id: String,
        /// Show permissions and skip confirmation. Required without a terminal.
        #[arg(long)]
        yes: bool,
    },
    /// Disable an extension without deleting its files.
    Disable {
        /// Extension name, such as `rtk`.
        #[arg(value_name = "NAME")]
        id: String,
    },
}

/// Clap alone would take the text as a JSON string.
fn json(text: &str) -> Result<serde_json::Value, serde_json::Error> {
    serde_json::from_str(text)
}
