//! CLI arguments for `rho triggers`.

use clap::Subcommand;
use rho_protocol::PermissionMode;

use super::machines::parse_permission_mode;

#[derive(Subcommand, Clone, Debug, PartialEq, Eq)]
pub enum TriggersCommand {
    /// List the triggers and where each stands. The default.
    List {
        /// Print one JSON document instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Add a trigger, or replace the one of its name.
    ///
    /// Each run gets a new session in the current folder, or goes to the one
    /// --session names. Without --every, --at or --once, it runs only by `rho
    /// triggers run`.
    Add {
        /// Names the trigger, once on this machine.
        #[arg(value_name = "NAME")]
        name: String,
        /// What the session is told each time. Multiple words are joined
        /// with spaces.
        #[arg(value_name = "PROMPT", required = true, num_args = 1..)]
        prompt: Vec<String>,
        /// Run it this often, such as 5m, 1h or 1day; at most once a minute.
        #[arg(long, value_name = "TIME", conflicts_with = "at")]
        every: Option<String>,
        /// Run it each day at this time of this machine's, such as 09:00.
        #[arg(long, value_name = "HH:MM")]
        at: Option<String>,
        /// Deliver once at a timestamp with offset, or on the first result of --check with --every.
        /// Put the prompt before --once. A value immediately after --once is always a timestamp.
        #[arg(long, num_args = 0..=1, value_name = "TIMESTAMP", conflicts_with_all = ["at", "daily_limit"])]
        once: Option<Option<String>>,
        /// Run this shell command first, for up to 60 seconds. Lines it did
        /// not print before go with the prompt; without any, nothing is
        /// sent. Repeating checks count their first output as seen.
        #[arg(long, value_name = "COMMAND")]
        check: Option<String>,
        /// Open one session for each item. The first word of each line that
        /// --check prints says which item it is, so `4211 build failed` and
        /// later `4211 passed` go to the same session. Without --check, pipe
        /// the lines to `rho triggers run NAME --stdin`.
        #[arg(long, conflicts_with_all = ["session", "once"])]
        per_item: bool,
        /// Send to this session each time: its UUID or a unique prefix.
        #[arg(long, value_name = "ID")]
        session: Option<String>,
        /// Let it run up to this many times in 24 hours, from 1 to 1440.
        /// Without this, it is 50. Only a person can set it.
        #[arg(long, value_name = "COUNT")]
        daily_limit: Option<u32>,
        /// Run each new session as this agent, by its id.
        #[arg(long, value_name = "NAME")]
        agent: Option<String>,
        /// Open each new session in this mode: bypass, auto, allow_edits,
        /// plan, or supervised.
        #[arg(long, value_name = "MODE", value_parser = parse_permission_mode)]
        permission_mode: Option<PermissionMode>,
    },
    /// Run a trigger now, paused or not.
    Run {
        #[arg(value_name = "NAME")]
        name: String,
        /// Send the text on stdin with the prompt, and don't run the check.
        /// Without this, stdin is not read.
        #[arg(long)]
        stdin: bool,
    },
    /// Stop a trigger from running by itself.
    Pause {
        #[arg(value_name = "NAME")]
        name: String,
    },
    /// Let a paused trigger run by itself again.
    Resume {
        #[arg(value_name = "NAME")]
        name: String,
    },
    /// Remove a trigger. Its sessions stay.
    Rm {
        #[arg(value_name = "NAME")]
        name: String,
    },
}
