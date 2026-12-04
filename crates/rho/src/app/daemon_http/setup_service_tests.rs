use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;

use super::{render, ServiceSpec};
use crate::daemon::{ServiceFiles, ServiceManager};

fn service(manager: ServiceManager) -> ServiceFiles {
    ServiceFiles::daemon_http(manager, Path::new("/nonexistent"), None)
}

fn spec(program: &str, environment: &[(&str, &str)]) -> ServiceSpec {
    ServiceSpec {
        program: PathBuf::from(program),
        args: [
            "daemon",
            "serve",
            "--http",
            "100.101.102.103:8766",
            "--allow-host",
            "devbox",
        ]
        .map(str::to_owned)
        .to_vec(),
        environment: environment
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
    }
}

// Covers: the systemd unit runs the bridge as `docs/daemon.md` documents it,
// with paths and values that hold systemd's special characters (`%`
// specifiers, `$` variables, quotes, backslashes, spaces) quoted so systemd
// reads them back as written. Each escape was checked by running such a unit
// under systemd 249, which also refuses a quote in the executable's path.
// Owner: bridge service file (pure).
#[test]
fn the_systemd_unit_quotes_what_systemd_would_expand() {
    let spec = spec(
        "/home/me/50%$ x/rho",
        &[
            ("PATH", "/home/me/.local/bin:/usr/bin"),
            ("RHO_HOME", "/home/me/50%$ \"x\" \\b"),
        ],
    );
    assert_eq!(
        render(
            &service(ServiceManager::Systemd),
            &spec,
            Path::new("/home/me")
        )
        .expect("a unit"),
        r#"# Written by `rho daemon bridge setup`, which rewrites it; `rho daemon bridge remove` removes it.
[Unit]
Description=rho daemon HTTP WebSocket bridge
After=network.target

[Service]
ExecStart="/home/me/50%%$ x/rho" "daemon" "serve" "--http" "100.101.102.103:8766" "--allow-host" "devbox"
Environment="PATH=/home/me/.local/bin:/usr/bin"
Environment="RHO_HOME=/home/me/50%%$ \"x\" \\b"
# Stop only the bridge. The daemon keeps running its turns.
KillMode=process
Restart=always
RestartSec=10

[Install]
WantedBy=default.target
"#
    );
    assert!(render(
        &service(ServiceManager::Systemd),
        &self::spec("/home/me/it's/rho", &[]),
        Path::new("/home/me")
    )
    .is_err());
}

// Covers: the launchd agent runs the bridge as `docs/daemon.md` documents
// it, logging under the home's `Library/Logs`, with XML's special
// characters escaped.
// Owner: bridge service file (pure).
#[test]
fn the_launchd_agent_escapes_xml() {
    let spec = spec(
        "/Applications/R&D <rho>/rho",
        &[("PATH", "/opt/homebrew/bin:/usr/bin")],
    );
    assert_eq!(
        render(
            &service(ServiceManager::Launchd),
            &spec,
            Path::new("/Users/me")
        )
        .expect("a plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- Written by `rho daemon bridge setup`, which rewrites it; `rho daemon bridge remove` removes it. -->
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>dev.rho.daemon-http</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Applications/R&amp;D &lt;rho&gt;/rho</string>
    <string>daemon</string>
    <string>serve</string>
    <string>--http</string>
    <string>100.101.102.103:8766</string>
    <string>--allow-host</string>
    <string>devbox</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>/opt/homebrew/bin:/usr/bin</string>
  </dict>
  <!-- Stop only the bridge. The daemon keeps running its turns. -->
  <key>AbandonProcessGroup</key>
  <true/>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>StandardErrorPath</key>
  <string>/Users/me/Library/Logs/rho-daemon-http.log</string>
</dict>
</plist>
"#
    );
}
