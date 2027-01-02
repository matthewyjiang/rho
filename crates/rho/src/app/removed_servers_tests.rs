use pretty_assertions::assert_eq;
use rho_daemon_link::daemon::ServiceManager::{Launchd, Systemd};

use super::{setup_in, Server};

// Covers: the command rho prints to replace a service a person saved carries
// that service's own options, its --config too, whole and quoted for a shell;
// none is printed for one that runs rho through a shell or a script, or whose
// options only systemd can fill in.
// Owner: what is left of the separate servers, pure.
#[test]
fn a_saved_service_gives_the_setup_that_replaces_it() {
    let unit = |start: &str| format!("[Service]\nExecStart={start}\nRestart=always\n");
    let plist = |arguments: &[&str]| {
        let arguments: String = arguments
            .iter()
            .map(|argument| format!("<string>{argument}</string>\n"))
            .collect();
        format!(
            "<key>ProgramArguments</key>\n<array>\n{arguments}</array>\n<string>/tmp/log</string>"
        )
    };
    let cases = [
        (
            Systemd,
            unit("%h/.local/bin/rho mcp serve --http 127.0.0.1:8765 \\\n  --name \"my hub\""),
            Some("rho mcp setup --http 127.0.0.1:8765    --name \"my hub\""),
        ),
        (
            Systemd,
            unit("\"/opt/rho\" --config /etc/alt.toml mcp serve --http 127.0.0.1:8765"),
            Some("rho --config /etc/alt.toml mcp setup --http 127.0.0.1:8765"),
        ),
        (
            Systemd,
            unit("/bin/sh -c 'exec /usr/bin/rho mcp serve --http 127.0.0.1:8765'"),
            None,
        ),
        (
            Systemd,
            unit("/opt/rho mcp serve --http 127.0.0.1:8765 --name %H"),
            None,
        ),
        (Systemd, unit("/home/me/serve.sh"), None),
        (
            Launchd,
            plist(&[
                "/opt/rho",
                "mcp",
                "serve",
                "--http",
                "127.0.0.1:8765",
                "--name",
                "me &amp; you",
            ]),
            Some("rho mcp setup --http 127.0.0.1:8765 --name 'me & you'"),
        ),
        (
            Launchd,
            plist(&["/bin/sh", "-c", "rho mcp serve --http 127.0.0.1:8765"]),
            None,
        ),
    ];
    for (manager, text, setup) in cases {
        assert_eq!(
            setup_in(manager, Server::Mcp, &text).as_deref(),
            setup,
            "{text}"
        );
    }
}
