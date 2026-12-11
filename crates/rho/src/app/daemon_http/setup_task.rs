//! The scheduled task `rho daemon bridge setup` registers on Windows to
//! keep `rho daemon serve --http` running (`docs/bridge.md`, On Windows):
//! its definition, as `schtasks /create /xml` reads it, and the command
//! line its action runs. Pure; `daemon::ServiceFiles` installs it.

use super::setup_service::{utf8, ServiceSpec, WRITTEN_BY_SETUP};
use crate::daemon::xml_escape;

/// How often the task starts the bridge again while none runs, which is
/// also how long a bridge that stopped waits for it: Task Scheduler's
/// shortest repetition (`Interval` in its schema), which restarted a
/// killed bridge within 59 s on a runner (the design's run R3).
const REPETITION: &str = "<Repetition>\n\
     \x20       <Interval>PT1M</Interval>\n\
     \x20       <StopAtDurationEnd>false</StopAtDurationEnd>\n\
     \x20     </Repetition>";

/// A scheduled task's definition that runs `spec` as `user`, a SID: at that
/// user's login only, which a user may register for themselves without
/// elevation, and from its registration, as a logon trigger's repetition
/// starts only once a login fires it; then every minute, which restarts a
/// bridge that stopped and, by `IgnoreNew`, starts nothing while one runs.
/// With their own token at its limited level, so it reads the credential
/// store they do, at normal priority (`4`), which a daemon the bridge
/// starts inherits, where a task's default (`7`) is below normal. Under
/// `conhost --headless`, which opens no console window, and keeps the task
/// running while a bridge that took over from the first one, after an
/// update, runs on in its console. Without a time limit, and on battery
/// too.
pub(super) fn scheduled_task(spec: &ServiceSpec, user: &str) -> anyhow::Result<String> {
    let user = xml_escape(user);
    let arguments = xml_escape(&format!("--headless {}", task_command_line(spec)?));
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n\
         <!-- {WRITTEN_BY_SETUP} -->\n\
         <!-- {} -->\n\
         <Task version=\"1.4\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n\
         \x20 <RegistrationInfo>\n\
         \x20   <Description>rho daemon HTTP WebSocket bridge</Description>\n\
         \x20 </RegistrationInfo>\n\
         \x20 <Triggers>\n\
         \x20   <LogonTrigger>\n\
         \x20     <Enabled>true</Enabled>\n\
         \x20     <UserId>{user}</UserId>\n\
         \x20     {REPETITION}\n\
         \x20   </LogonTrigger>\n\
         \x20   <RegistrationTrigger>\n\
         \x20     <Enabled>true</Enabled>\n\
         \x20     {REPETITION}\n\
         \x20   </RegistrationTrigger>\n\
         \x20 </Triggers>\n\
         \x20 <Principals>\n\
         \x20   <Principal id=\"Author\">\n\
         \x20     <UserId>{user}</UserId>\n\
         \x20     <LogonType>InteractiveToken</LogonType>\n\
         \x20     <RunLevel>LeastPrivilege</RunLevel>\n\
         \x20   </Principal>\n\
         \x20 </Principals>\n\
         \x20 <Settings>\n\
         \x20   <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\n\
         \x20   <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\n\
         \x20   <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\n\
         \x20   <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\n\
         \x20   <Priority>4</Priority>\n\
         \x20 </Settings>\n\
         \x20 <Actions Context=\"Author\">\n\
         \x20   <Exec>\n\
         \x20     <Command>conhost.exe</Command>\n\
         \x20     <Arguments>{arguments}</Arguments>\n\
         \x20   </Exec>\n\
         \x20 </Actions>\n\
         </Task>\n",
        spec.pair_with.record()
    ))
}

/// The command line the task's conhost runs: `spec`'s program and
/// arguments, through `cmd /c set …&&` only when it has variables to set,
/// as a task sets none of its own.
fn task_command_line(spec: &ServiceSpec) -> anyhow::Result<String> {
    let program = utf8(&spec.program)?;
    for value in std::iter::once(program)
        .chain(spec.args.iter().map(String::as_str))
        .chain(spec.environment.iter().map(|(_, value)| value.as_str()))
    {
        // Task Scheduler expands `%NAME%`, cmd ends a quoted value at a
        // quote, and neither carries a line break.
        if value.contains(['"', '%', '\n', '\r']) {
            anyhow::bail!(
                "a scheduled task cannot run the bridge with {value:?}, which holds a quote, a percent sign or a line break"
            );
        }
    }
    let run = std::iter::once(quoted(program))
        .chain(spec.args.iter().map(|arg| quoted_if_needed(arg)))
        .collect::<Vec<_>>()
        .join(" ");
    if spec.environment.is_empty() {
        return Ok(run);
    }
    // `/s`: cmd runs what is between the outer quotes as it is. `/v:off`:
    // it expands no `!NAME!`, whatever the registry turns on. A quoted
    // `set "NAME=value"` sets exactly what is between its quotes.
    let set: String = spec
        .environment
        .iter()
        .map(|(name, value)| format!("set \"{name}={value}\"&& "))
        .collect();
    Ok(format!("cmd.exe /d /v:off /s /c \"{set}{run}\""))
}

/// `arg` quoted as a Windows program reads it back from a command line. It
/// holds no quote ([`task_command_line`] refuses one), so only the
/// backslashes before the closing quote need doubling.
fn quoted(arg: &str) -> String {
    let trailing = arg.len() - arg.trim_end_matches('\\').len();
    format!("\"{arg}{}\"", "\\".repeat(trailing))
}

/// `arg` as it is, or [`quoted`] when it is empty or holds a space or a
/// character cmd would take as an operator.
fn quoted_if_needed(arg: &str) -> String {
    if arg.is_empty() || arg.contains([' ', '\t', '&', '|', '<', '>', '^', '(', ')']) {
        quoted(arg)
    } else {
        arg.to_owned()
    }
}

#[cfg(test)]
#[path = "setup_task_tests.rs"]
mod tests;
