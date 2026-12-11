use std::path::PathBuf;

use pretty_assertions::assert_eq;

use super::scheduled_task;
use crate::app::daemon_http::setup_service::{PairWith, ServiceSpec};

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

// Covers: the scheduled task runs the bridge as `docs/bridge.md` documents
// it: at this user's login and from its registration, again every minute
// while it stopped, never a second one, at normal priority, under `conhost --headless` so no console window opens, with
// the program quoted as Windows reads it back; with variables to set, it
// sets them through `cmd /c`, as a task sets none. A value Task Scheduler
// would expand or cmd would cut short is refused.
// Owner: bridge scheduled task (pure).
#[test]
fn the_scheduled_task_runs_the_bridge_at_login_under_a_hidden_console() {
    let user = "S-1-5-21-1-2-3-1001";
    let plain = scheduled_task(&spec(r"C:\Program Files\rho\rho.exe", &[]), user).expect("a task");
    let with_variables = scheduled_task(
        &spec(
            r"C:\Users\me\bin\rho.exe",
            &[
                ("RHO_HOME", r"C:\Users\me\R&D home\"),
                ("RHO_CREDENTIAL_STORE", "file"),
            ],
        ),
        user,
    )
    .expect("a task");
    let arguments = |task: &str| {
        let (_, rest) = task.split_once("<Arguments>").expect("arguments");
        rest.split_once("</Arguments>")
            .expect("their end")
            .0
            .to_owned()
    };
    let refused = [r"C:\50% off\rho.exe", r#"C:\"rho"\rho.exe"#]
        .map(|program| scheduled_task(&spec(program, &[]), user).is_err());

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
