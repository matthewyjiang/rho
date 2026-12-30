//! What a person runs on a Mac to let other machines reach its bridge
//! through the macOS application firewall (`docs/bridge.md`, "The macOS
//! firewall"): what the Mac's own check says (`crate::app::daemon_http::macos_firewall`), and
//! what a machine that links with a Mac whose bridge took the connection
//! and went silent says (`crate::app::mesh::dial_budget`). Rho never runs
//! them itself.

/// The firewall's own command line tool.
pub(in crate::app) const SOCKETFILTERFW: &str = "/usr/libexec/ApplicationFirewall/socketfilterfw";

/// The two commands that allow `program` through the firewall: `--add`
/// lists it as allowed, and `--unblockapp` allows it where it was listed as
/// blocked.
#[cfg(any(target_os = "macos", test))]
pub(in crate::app) fn allow_commands(program: &str) -> String {
    commands_for(&shell_words::quote(program))
}

/// The two commands, as `allow_commands` gives them, for the rho on the
/// `PATH` of the shell that runs them, as `docs/bridge.md` gives them, for a Mac whose bridge's program
/// this machine can't see.
pub(crate) fn allow_path_rho_commands() -> String {
    commands_for(r#""$(command -v rho)""#)
}

/// Those two as one command, for a person to copy.
pub(crate) fn allow_path_rho_command() -> String {
    let rho = r#""$(command -v rho)""#;
    format!("sudo {SOCKETFILTERFW} --add {rho} && sudo {SOCKETFILTERFW} --unblockapp {rho}")
}

/// The two commands for `program`, already as a shell word.
fn commands_for(program: &str) -> String {
    format!(
        "`sudo {SOCKETFILTERFW} --add {program}` and `sudo {SOCKETFILTERFW} --unblockapp {program}`"
    )
}
