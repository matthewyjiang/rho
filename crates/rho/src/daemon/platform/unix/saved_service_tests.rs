use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

const UNIT: &str = "\
# Written by hand.
[Unit]
Description=rho MCP server
After=network.target
Wants=network-online.target

[Service]
ExecStart=%h/.local/bin/rho mcp serve \\
  # a comment does not end it
  --http 127.0.0.1:8765
Environment=PATH=/usr/bin SECRET=x
KillMode=process
Restart=always
RestartSec=10

[Install]
WantedBy=default.target
";

// Covers: a unit as the docs have it can be taken over, and one with any
// setting rho's service would lose cannot, named without its value, which
// may be a secret.
// Owner: what systemd says of a saved service (pure).
#[test]
fn a_unit_with_a_setting_rho_does_not_know_names_it() {
    assert_eq!(foreign_in_unit(UNIT), None);
    for (setting, named) in [
        ("[Service]\nMemoryMax=1G", "MemoryMax"),
        (
            "[Service]\nExecStartPre=/bin/x --token secret",
            "ExecStartPre",
        ),
        ("[Service]\nEnvironmentFile=/x", "EnvironmentFile"),
        ("[Service]\nType=notify", "Type"),
        ("[Unit]\nAfter=network.target vpn.service", "After"),
        ("[Install]\nWantedBy=graphical-session.target", "WantedBy"),
        ("[Unit]\nRestart=always", "Restart"),
        ("[Other]\nDescription=x", "Description"),
        // A backslash goes on over the next line only as the last character.
        ("[Service]\nEnvironment=A=b \\ \nMemoryMax=1G", "MemoryMax"),
    ] {
        let unit = format!("{UNIT}{setting}\n");
        assert_eq!(foreign_in_unit(&unit).as_deref(), Some(named));
    }
}

// Covers: a service is taken over only where a stop of it spares the daemon
// and it comes back by itself, as its manager runs it, whatever its file says.
// Owner: what systemd says of a saved service (pure).
#[test]
fn a_unit_in_effect_differs_by_drop_in_file_or_needed_setting() {
    let definition = Path::new("/home/u/.config/systemd/user/rho-mcp.service");
    let shown = |drop_ins: &str, path: &str, kill: &str, restart: &str| {
        format!("Restart={restart}\nMainPID=7\nDropInPaths={drop_ins}\nFragmentPath={path}\nKillMode={kill}\n")
    };
    let own = definition.to_str().unwrap();
    let everyones = "/usr/lib/systemd/user/service.d/10-timeout-abort.conf";
    let its_own = "/home/u/.config/systemd/user/rho-mcp.service.d/x.conf";
    for (shown, foreign) in [
        (shown("", own, "process", "always"), None),
        (shown(everyones, own, "process", "always"), None),
        (
            shown(&format!("{everyones} {its_own}"), own, "process", "always"),
            Some(its_own),
        ),
        (shown("", "/etc/x", "process", "always"), Some("/etc/x")),
        (
            shown("", own, "control-group", "always"),
            Some("KillMode=control-group"),
        ),
        (
            shown("", own, "process", "on-failure"),
            Some("Restart=on-failure"),
        ),
    ] {
        assert_eq!(foreign_in_effect(&shown, definition).as_deref(), foreign);
    }
}

// Covers: the same for a launchd agent.
// Owner: what launchd says of a saved service (pure).
#[test]
fn an_agent_with_a_key_rho_does_not_know_names_it() {
    let agent = |change: Value| {
        let mut list = json!({
            "Label": "dev.rho.mcp",
            "ProgramArguments": ["/opt/homebrew/bin/rho", "mcp", "serve"],
            "EnvironmentVariables": {"PATH": "/usr/bin"},
            "AbandonProcessGroup": true,
            "RunAtLoad": true,
            "KeepAlive": true,
            "StandardErrorPath": "/tmp/rho.log",
        });
        let list = list.as_object_mut().unwrap();
        list.extend(change.as_object().unwrap().clone());
        foreign_in_agent(list)
    };
    assert_eq!(agent(json!({})), None);
    for (change, named) in [
        (json!({"AbandonProcessGroup": false}), "AbandonProcessGroup"),
        (json!({"KeepAlive": {"SuccessfulExit": false}}), "KeepAlive"),
        (json!({"RunAtLoad": false}), "RunAtLoad"),
        (json!({"UserName": "x"}), "UserName"),
    ] {
        assert_eq!(agent(change).as_deref(), Some(named));
    }
}
