//! CLI arguments for `rho machines`.

use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};

use rho_protocol::PermissionMode;

/// A mode as `--permission-mode` takes it, for the daemon.
pub(super) fn parse_permission_mode(value: &str) -> Result<PermissionMode, String> {
    value
        .parse::<rho_other_agents::permission::PermissionMode>()
        .map(PermissionMode::from)
        .map_err(|error| error.to_string())
}

/// Whether `rho machines allow-vouched` turns the setting on or off.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum VouchSetting {
    On,
    Off,
}

/// `rho machines sync`'s subcommands.
#[derive(Subcommand, Clone, Debug, PartialEq, Eq)]
pub enum SyncCommand {
    /// Start syncing with this machine's settings, on the first machine.
    /// The others then run `rho machines sync join`. If another machine
    /// turns out to sync already, this one joins it instead.
    Start {
        /// Don't ask first.
        #[arg(short = 'y', long)]
        yes: bool,
    },
    /// Join the linked machines that sync, then choose for each setting that
    /// differs. It stays as it is until you do.
    Join {
        /// Ask nothing: each setting that differs stays as it is, as this
        /// machine's override.
        #[arg(long)]
        keep_separate: bool,
    },
    /// Settle what waits on this machine, one question each: settings left
    /// to choose, approvals, conflicts and overrides.
    Review,
    /// Stop syncing on this machine. It stays linked and keeps its current
    /// settings.
    Stop {
        /// Have every other machine that syncs stop too, each as soon as it
        /// is connected.
        #[arg(long)]
        everywhere: bool,
        /// Put back the values that syncing replaced here. Values given to
        /// other machines stay there. Possible for 7 days.
        #[arg(long)]
        restore: bool,
        /// Don't ask first.
        #[arg(short = 'y', long)]
        yes: bool,
    },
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
    ///
    /// With --all, this machine then links with every machine the other
    /// is linked with, as the other vouches for it to each. A MACHINE
    /// already linked with this one is not linked again.
    Link {
        /// The other machine's ssh host, or the link string it printed;
        /// with --all, a machine linked with this one already, too.
        #[arg(value_name = "HOST|STRING|MACHINE")]
        target: Option<String>,
        /// Print one JSON document instead of text. Without HOST or STRING,
        /// prints the link string and when it expires, and does not wait.
        /// With --all, says what came of each machine.
        #[arg(long)]
        json: bool,
        /// Then link with the other machine's direct links only. Exits
        /// with an error unless every one of them is linked with this one.
        #[arg(long, requires = "target")]
        all: bool,
        /// Run this `rho` on HOST instead of searching its PATH,
        /// ~/.local/bin and mise's shims.
        #[arg(long, value_name = "PATH")]
        rho: Option<String>,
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
        /// Have every machine linked with this one unlink it too, each as
        /// soon as it is connected; `rho machines` lists those yet to.
        #[arg(long)]
        everywhere: bool,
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
        #[arg(long, conflicts_with = "all")]
        json: bool,
        /// Once the device paired, print a pairing string for it from each
        /// machine linked with this one, as this machine vouches for it
        /// there, waiting for each asleep or unreachable machine to come
        /// online. Exits with an error unless every machine gave one.
        #[arg(long)]
        all: bool,
    },
    /// Unpair a device: it can no longer reach this machine.
    Unpair {
        /// The device's name, as `rho machines` lists it; with
        /// --everywhere, its client id too.
        #[arg(value_name = "DEVICE")]
        device: String,
        /// Revoke it on every machine linked with this one too, each as
        /// soon as it is connected; `rho machines` lists those yet to.
        #[arg(long)]
        everywhere: bool,
        /// With --everywhere, don't ask first.
        #[arg(short = 'y', long, requires = "everywhere")]
        yes: bool,
    },
    /// Turn on or off whether this machine accepts devices, and machines,
    /// that the machines linked with it vouch for. On until turned off.
    AllowVouched {
        #[arg(value_name = "SETTING")]
        setting: VouchSetting,
    },
    /// Stop listing a revoke that never reached a machine unlinked before
    /// it revoked the device, once the device is revoked there directly.
    Dismiss {
        /// The device revoked, by the name `rho machines` lists, or its
        /// client id.
        #[arg(value_name = "DEVICE")]
        device: String,
        /// The machine unlinked, by the name `rho machines` lists or its
        /// id.
        #[arg(value_name = "MACHINE")]
        machine: String,
    },
    /// Keep settings the same on your machines (experimental).
    ///
    /// Without a subcommand, says which machines sync and what waits for
    /// you here. A setting you change for all machines reaches each one
    /// that syncs; a machine can keep a value of its own as an override.
    #[command(args_conflicts_with_subcommands = true)]
    Sync {
        #[command(subcommand)]
        command: Option<SyncCommand>,
        /// Print one JSON document instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Rename this machine. Pairing strings, push alerts and machines it
    /// links with from now on call it by this name.
    Rename {
        #[arg(value_name = "NAME")]
        name: String,
    },
}
