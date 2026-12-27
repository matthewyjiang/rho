use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;

use super::{
    allowed_hosts, program, render, sets_rho_home, Installed, NoPairWith, PairWith, ServiceSpec,
    Unpairable,
};
use crate::{
    app::daemon_http::setup_task::scheduled_task,
    daemon::{ServiceFiles, ServiceManager},
};

fn service(manager: ServiceManager) -> ServiceFiles {
    ServiceFiles::daemon_http(manager, Path::new("/nonexistent"), None)
}

/// The service running `program` with `environment`.
pub(in crate::app::daemon_http) fn spec(
    program: &str,
    environment: &[(&str, &str)],
) -> ServiceSpec {
    ServiceSpec {
        program: PathBuf::from(program),
        environment: environment
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
    }
}

// Covers: the systemd unit starts the daemon every minute, with a path and
// values that hold systemd's special characters (`%` specifiers, `$`
// variables, quotes, backslashes, spaces) quoted so systemd
// reads them back as written. Each escape was checked by running such a unit
// under systemd 249, which also refuses a quote in the executable's path.
// Owner: service file (pure).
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
        r#"# Written by `rho daemon service on`, which rewrites it; `rho daemon service off` removes it.
[Unit]
Description=Keeps the rho daemon running

[Service]
Type=exec
ExecStart="/home/me/50%%$ x/rho" daemon start
Environment="PATH=/home/me/.local/bin:/usr/bin"
Environment="RHO_HOME=/home/me/50%%$ \"x\" \\b"
StandardOutput=null
SyslogLevel=warning
LogLevelMax=notice
# The daemon it started runs on.
KillMode=process
# Checks again every minute.
Restart=always
RestartSec=60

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

// Covers: the launchd agent starts the daemon every minute, logging under the home's `Library/Logs`, with XML's special
// characters escaped, and the program it runs reads back unescaped, as the
// firewall check needs it.
// Owner: service file (pure).
// Unix: the log's path joins the home with `/`.
#[cfg(unix)]
#[test]
fn the_launchd_agent_escapes_xml() {
    let program = "/Applications/R&D <\"rho's\">/rho";
    let spec = spec(program, &[("PATH", "/opt/homebrew/bin:/usr/bin")]);
    let text = render(
        &service(ServiceManager::Launchd),
        &spec,
        Path::new("/Users/me"),
    )
    .expect("a plist");
    assert_eq!(
        text,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- Written by `rho daemon service on`, which rewrites it; `rho daemon service off` removes it. -->
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>dev.rho.daemon-http</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Applications/R&amp;D &lt;&quot;rho&apos;s&quot;&gt;/rho</string>
    <string>daemon</string>
    <string>start</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>/opt/homebrew/bin:/usr/bin</string>
  </dict>
  <!-- The daemon it started runs on. -->
  <key>AbandonProcessGroup</key>
  <true/>
  <key>RunAtLoad</key>
  <true/>
  <!-- Checks again every minute. -->
  <key>StartInterval</key>
  <integer>60</integer>
  <key>ProcessType</key>
  <string>Interactive</string>
  <key>StandardErrorPath</key>
  <string>/Users/me/Library/Logs/rho-daemon-http.log</string>
</dict>
</plist>
"#
    );
}

// Covers: where clients pair with the bridge an earlier setup installed is
// read back from its service file, a proxy's address with its `-` escaped
// included, and each file it cannot be read from is told apart, since each
// needs another command.
// Owner: service file (pure).
#[test]
fn an_earlier_bridges_service_says_where_clients_pair() {
    let earlier = "# Written by `rho daemon bridge setup`, which rewrites it; `rho daemon bridge remove` removes it.\n";
    let recorded =
        r#"# rho-bridge-pair {"url":"wss://rho\u002ddev.example.com/ws","listen":"[::1]:8766"}"#;
    let in_xml = format!("<!-- {} -->", recorded.trim_start_matches("# "));
    let pair_with = || PairWith {
        url: "wss://rho-dev.example.com/ws"
            .parse()
            .expect("a bridge URL"),
        listen: "[::1]:8766".parse().expect("an address"),
    };
    let home = tempfile::tempdir().expect("a home");
    let service = ServiceFiles::daemon_http(ServiceManager::Systemd, home.path(), None);
    std::fs::create_dir_all(service.definition.parent().expect("a directory")).expect("mkdir");
    let rho = render(&service, &spec("/usr/bin/rho", &[]), home.path()).expect("a unit");
    let cases = [
        (None, Err(Unpairable::NotInstalled)),
        (Some(format!("{earlier}{recorded}\n")), Ok(pair_with())),
        (Some(format!("{earlier}{in_xml}\n")), Ok(pair_with())),
        (Some(earlier.to_owned()), Err(Unpairable::Unrecorded)),
        (Some("[Unit]\n".to_owned()), Err(Unpairable::ByHand)),
        (Some(rho), Err(Unpairable::NotInstalled)),
    ];
    for (text, expected) in cases {
        if let Some(text) = &text {
            std::fs::write(&service.definition, text).expect("a unit");
        }
        let installed = Installed::of(&service).expect("a readable file");
        let pairs = installed.pair_with().map_err(|error| match error {
            NoPairWith::Unpairable(unpairable) => unpairable,
            NoPairWith::Unreadable(error) => panic!("not an Unpairable: {error:#}"),
        });
        assert_eq!(pairs, expected, "{text:?}");
    }
}

// Covers: the `Host` names a moved bridge allows are those its own service
// had, from the file of each manager as an earlier rho wrote it.
// Owner: service file (pure).
#[test]
fn an_earlier_bridges_hosts_are_read_from_its_service() {
    let files = [
        r#"ExecStart="/usr/bin/rho" "daemon" "serve" "--http" "[::1]:8766" "--allow-host" "devbox" "--allow-host" "[fd00::1]:443""#,
        "<string>--allow-host</string>\n    <string>devbox</string>\n    <string>--allow-host</string>\n    <string>[fd00::1]:443</string>\n  </array>",
        "<Arguments>--headless cmd.exe /s /c &quot;rho daemon serve --allow-host devbox --allow-host [fd00::1]:443&quot;</Arguments>",
    ];
    assert_eq!(
        files.map(allowed_hosts),
        [(); 3].map(|()| vec!["devbox".to_owned(), "[fd00::1]:443".to_owned()])
    );
    assert!(allowed_hosts("ExecStart=\"rho\" \"daemon\" \"serve\"").is_empty());
}

// Covers: the program a service runs and the rho home it serves are read back
// as they were, from each manager's file, with the characters that file
// escapes, so a rho at such a path isn't taken for gone, nor another home's
// service for this one's.
// Owner: service file (pure).
#[test]
fn the_program_and_home_read_back_from_each_managers_file() {
    let environment = [("RHO_HOME", "/home/me/R&D's 5")];
    let homes = ["/home/me/R&D's 5", "/home/me/R&D's"].map(Path::new);
    // systemd runs no program whose path holds a quote.
    let systemd = spec("/home/me/50% <R&D> $x/rho", &environment);
    let launchd = spec("/home/me/50% <R&D>'s $x/rho", &environment);
    let windows = spec(r"C:\Users\me\R&D's\rho.exe", &environment);
    let rendered = |manager, spec| {
        render(&service(manager), spec, Path::new("/home/me")).expect("a service's file")
    };
    let cases = [
        (
            ServiceManager::Systemd,
            rendered(ServiceManager::Systemd, &systemd),
            &systemd,
        ),
        (
            ServiceManager::Launchd,
            rendered(ServiceManager::Launchd, &launchd),
            &launchd,
        ),
        (
            ServiceManager::TaskScheduler,
            scheduled_task(&windows, "S-1-5-21-1-2-3-1001").expect("a task"),
            &windows,
        ),
    ];
    for (manager, text, spec) in cases {
        let serves = homes.map(|home| sets_rho_home(manager, &text, home).expect("UTF-8"));
        assert_eq!(
            (program(manager, &text).as_ref(), serves),
            (Some(&spec.program), [true, false]),
            "{manager:?}"
        );
    }
}
