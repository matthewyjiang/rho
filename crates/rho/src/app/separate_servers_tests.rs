use pretty_assertions::assert_eq;
use rho_daemon_link::daemon::ServiceManager::{Launchd, Systemd};

use super::options_in;

// Covers: the command rho prints to replace a service a person saved carries
// that service's own options, whole and quoted for a shell.
// Owner: separate server notes, pure.
#[test]
fn a_saved_service_gives_its_options() {
    let plist = |arguments: &str| {
        format!("<key>ProgramArguments</key>\n<array>\n<string>/opt/rho</string>\n{arguments}</array>\n<string>/tmp/log</string>")
    };
    let cases = [
        (
            Systemd,
            "[Service]\nExecStart=%h/.local/bin/rho mcp serve --http 127.0.0.1:8765 \\\n  --name \"my hub\"\nRestart=always\n".to_owned(),
            Some("--http 127.0.0.1:8765    --name \"my hub\""),
        ),
        (Systemd, "[Service]\nExecStart=/home/me/serve.sh\n".to_owned(), None),
        (
            Launchd,
            plist("<string>mcp</string>\n<string>serve</string>\n<string>--http</string>\n<string>127.0.0.1:8765</string>\n<string>--name</string>\n<string>me &amp; you</string>\n"),
            Some("--http 127.0.0.1:8765 --name 'me & you'"),
        ),
        (Launchd, plist(""), None),
    ];
    for (manager, text, options) in cases {
        assert_eq!(options_in(manager, &text).as_deref(), options, "{text}");
    }
}
