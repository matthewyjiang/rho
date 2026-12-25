use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;

use super::{
    definition, launchd_program, render, Installed, NoPairWith, PairWith, ServiceSpec, Unpairable,
};
use crate::daemon::{ServiceFiles, ServiceManager};

fn service(manager: ServiceManager) -> ServiceFiles {
    ServiceFiles::daemon_http(manager, Path::new("/nonexistent"), None)
}

/// The bridge's service running `program` with `environment`, on a
/// NetBird address, as every service file test renders it.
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
        pair_with: PairWith {
            url: "ws://100.101.102.103:8766/ws"
                .parse()
                .expect("a bridge URL"),
            listen: "100.101.102.103:8766".parse().expect("an address"),
        },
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
# rho-bridge-pair {"url":"ws://100.101.102.103:8766/ws","listen":"100.101.102.103:8766"}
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
// characters escaped, and the program it runs reads back unescaped, as the
// firewall check needs it.
// Owner: bridge service file (pure).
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
        (text.as_str(), launchd_program(&text)),
        (
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- Written by `rho daemon bridge setup`, which rewrites it; `rho daemon bridge remove` removes it. -->
<!-- rho-bridge-pair {"url":"ws://100.101.102.103:8766/ws","listen":"100.101.102.103:8766"} -->
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>dev.rho.daemon-http</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Applications/R&amp;D &lt;&quot;rho&apos;s&quot;&gt;/rho</string>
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
"#,
            Some(PathBuf::from(program))
        )
    );
}

// Covers: `rho daemon bridge pair` reads back from either service file where
// setup said clients pair, a proxy's address with `--` included, which an
// XML comment may not hold as is, and an IPv6 bind.
// Owner: bridge service file (pure).
#[test]
fn the_service_file_records_where_clients_pair() {
    let pair_with = PairWith {
        url: "wss://rho-dev--1.example.com/a--b/ws"
            .parse()
            .expect("a bridge URL"),
        listen: "[::1]:8766".parse().expect("an address"),
    };
    let spec = ServiceSpec {
        pair_with: pair_with.clone(),
        ..spec("/usr/bin/rho", &[])
    };
    let files = [ServiceManager::Systemd, ServiceManager::Launchd].map(|manager| {
        (
            manager,
            render(&service(manager), &spec, Path::new("/home/me")),
        )
    });
    let task = (
        ServiceManager::TaskScheduler,
        definition(&spec).scheduled_task("S-1-5-21-1-2-3-1001"),
    );
    for (manager, text) in files.into_iter().chain([task]) {
        let text = text.expect("a file");
        let comments_hold_no_double_dash = text.split("<!--").skip(1).all(|rest| {
            !rest
                .split_once("-->")
                .map_or(rest, |(comment, _)| comment)
                .contains("--")
        });
        assert_eq!(
            (
                PairWith::read(&text).expect("a record"),
                comments_hold_no_double_dash
            ),
            (Some(pair_with.clone()), true),
            "{manager:?}"
        );
    }
}

// Covers: pair pairs only with a bridge setup installed and recorded, and
// tells each kind it cannot apart, since each needs another command: none
// installed, one saved by hand, one an earlier setup wrote without the
// record.
// Owner: bridge service file (pure).
#[test]
fn pair_finds_where_clients_reach_the_installed_bridge() {
    let spec = spec("/usr/bin/rho", &[]);
    let text = render(
        &service(ServiceManager::Systemd),
        &spec,
        Path::new("/home/me"),
    )
    .expect("a unit");
    let unrecorded: String = text
        .lines()
        .filter(|line| !line.contains("rho-bridge-pair"))
        .map(|line| format!("{line}\n"))
        .collect();
    let pairs = |installed: Installed| {
        installed.pair_with().map_err(|error| match error {
            NoPairWith::Unpairable(unpairable) => unpairable,
            NoPairWith::Unreadable(error) => panic!("not an Unpairable: {error:#}"),
        })
    };
    assert_eq!(
        [
            pairs(Installed::BySetup(text)),
            pairs(Installed::Absent),
            pairs(Installed::ByHand),
            pairs(Installed::BySetup(unrecorded)),
        ],
        [
            Ok(spec.pair_with.clone()),
            Err(Unpairable::NotInstalled),
            Err(Unpairable::ByHand),
            Err(Unpairable::Unrecorded),
        ]
    );
}

// Covers: the scheduled task runs the bridge as `docs/bridge.md` documents
// it: at this user's login and from its registration, again every minute
// while it stopped, never a second one, at normal priority, under
// `conhost --headless` so no console window opens, with the program
// quoted as Windows reads it back; with variables to set, it sets them
// through `cmd /c`, as a task sets none. A value Task Scheduler would
// expand or cmd would cut short is refused.
// Owner: bridge scheduled task (pure).
#[test]
fn the_scheduled_task_runs_the_bridge_at_login_under_a_hidden_console() {
    let user = "S-1-5-21-1-2-3-1001";
    let plain = definition(&spec(r"C:\Program Files\rho\rho.exe", &[]))
        .scheduled_task(user)
        .expect("a task");
    let with_variables = definition(&spec(
        r"C:\Users\me\bin\rho.exe",
        &[
            ("RHO_HOME", r"C:\Users\me\R&D home\"),
            ("RHO_CREDENTIAL_STORE", "file"),
        ],
    ))
    .scheduled_task(user)
    .expect("a task");
    let arguments = |task: &str| {
        let (_, rest) = task.split_once("<Arguments>").expect("arguments");
        rest.split_once("</Arguments>")
            .expect("their end")
            .0
            .to_owned()
    };
    let refused = [r"C:\50% off\rho.exe", r#"C:\"rho"\rho.exe"#].map(|program| {
        definition(&spec(program, &[]))
            .scheduled_task(user)
            .is_err()
    });

    assert_eq!(
        (plain.as_str(), arguments(&with_variables), refused),
        (
            r#"<?xml version="1.0" encoding="UTF-16"?>
<!-- Written by `rho daemon bridge setup`, which rewrites it; `rho daemon bridge remove` removes it. -->
<!-- rho-bridge-pair {"url":"ws://100.101.102.103:8766/ws","listen":"100.101.102.103:8766"} -->
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>rho daemon HTTP WebSocket bridge</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>S-1-5-21-1-2-3-1001</UserId>
      <Repetition>
        <Interval>PT1M</Interval>
        <StopAtDurationEnd>false</StopAtDurationEnd>
      </Repetition>
    </LogonTrigger>
    <RegistrationTrigger>
      <Enabled>true</Enabled>
      <Repetition>
        <Interval>PT1M</Interval>
        <StopAtDurationEnd>false</StopAtDurationEnd>
      </Repetition>
    </RegistrationTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>S-1-5-21-1-2-3-1001</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>conhost.exe</Command>
      <Arguments>--headless &quot;C:\Program Files\rho\rho.exe&quot; daemon serve --http 100.101.102.103:8766 --allow-host devbox</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
            r#"--headless cmd.exe /d /v:off /s /c &quot;set &quot;RHO_HOME=C:\Users\me\R&amp;D home\&quot;&amp;&amp; set &quot;RHO_CREDENTIAL_STORE=file&quot;&amp;&amp; &quot;C:\Users\me\bin\rho.exe&quot; daemon serve --http 100.101.102.103:8766 --allow-host devbox&quot;"#
                .to_owned(),
            [true, true],
        )
    );
}
