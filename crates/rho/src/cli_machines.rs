//! CLI arguments for `rho machines`.

use std::path::PathBuf;

use clap::Subcommand;

use rho_protocol::PermissionMode;

/// A mode as `--permission-mode` takes it, for the daemon.
fn parse_permission_mode(value: &str) -> Result<PermissionMode, String> {
    value
        .parse::<crate::permission::PermissionMode>()
        .map(PermissionMode::from)
        .map_err(|error| error.to_string())
}

#[derive(Subcommand, Clone, Debug, PartialEq, Eq)]
pub enum MachinesCommand {
    /// List this machine, the machines linked with it and what each may do,
    /// and the devices paired with it. The default.
    List {
        /// Print one JSON document instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Show one linked machine: where it is reached, when it was linked,
    /// and what each of the two may do on the other.
    Show {
        /// The machine, by the name this machine calls it or its id.
        #[arg(value_name = "MACHINE")]
        machine: String,
        /// Print one JSON document instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Link another machine with this one, both ways, once.
    ///
    /// With a HOST, over your own ssh to it: rho there prints a one-time
    /// link string, which this machine redeems. With a link string another
    /// machine printed (`rho_pair_2_…`), redeems it. With neither, prints a
    /// link string to give the other machine, good once within 10
    /// minutes, and waits for it to link. Either way, both machines listen
    /// for each other from then on: linking turns each one's bridge on.
    Link {
        /// The other machine's ssh host, or the link string it printed.
        #[arg(value_name = "HOST|STRING")]
        target: Option<String>,
        /// Print one JSON document instead of text. Without HOST or STRING,
        /// prints the link string and when it expires, and does not wait.
        #[arg(long)]
        json: bool,
        /// The `rho` to run on HOST over ssh. A non-interactive ssh shell
        /// often lacks `~/.local/bin` or mise's shims on its `PATH`.
        #[arg(long, value_name = "PATH", default_value = "rho")]
        rho: String,
    },
    /// Set what a linked machine may do here: start sessions, up to a
    /// permission mode, in any folder or only some.
    ///
    /// Unless --no-sessions, the machine may start sessions; what is not
    /// named stays as it was.
    Allow {
        /// The machine, by the name this machine calls it or its id.
        #[arg(value_name = "MACHINE")]
        machine: String,
        /// The most permissive mode a session it starts here runs in:
        /// plan, supervised, allow_edits, auto, or bypass.
        #[arg(long, value_name = "MODE", value_parser = parse_permission_mode)]
        up_to: Option<PermissionMode>,
        /// Only in this folder on this machine, with everything under it.
        /// May be repeated.
        #[arg(long = "folder", value_name = "DIR")]
        folders: Vec<PathBuf>,
        /// In any folder.
        #[arg(long, conflicts_with = "folders")]
        any_folder: bool,
        /// It may only list, read and wait for sessions here, not start or
        /// drive them.
        #[arg(long, conflicts_with_all = ["up_to", "folders", "any_folder"])]
        no_sessions: bool,
    },
    /// Unlink a machine: forget it, and revoke the credential it reaches
    /// this machine with.
    Unlink {
        /// The machine, by the name this machine calls it or its id.
        #[arg(value_name = "MACHINE")]
        machine: String,
        /// Don't ask first.
        #[arg(short = 'y', long)]
        yes: bool,
    },
    /// Pair a device, such as a phone, with this machine: prints a QR code
    /// and a pairing string, good once within 10 minutes, and waits for
    /// the device.
    Pair {
        /// The device's name, which `rho machines unpair` takes. Without
        /// it, the device names itself.
        #[arg(long, value_name = "NAME")]
        name: Option<String>,
        /// Print the pairing string and when it expires as one JSON
        /// document, and don't wait.
        #[arg(long)]
        json: bool,
    },
    /// Unpair a device: it can no longer reach this machine.
    Unpair {
        /// The device's name, as `rho machines` lists it.
        #[arg(value_name = "DEVICE")]
        device: String,
    },
    /// Rename this machine. Pairing strings, push alerts and machines it
    /// links with from now on call it by this name.
    Rename {
        #[arg(value_name = "NAME")]
        name: String,
    },
}
