//! The scheduled task that keeps Rho running on Windows (`setup_service`):
//! its definition, as `schtasks /create /xml` reads it, and the command
//! line its action runs. Pure; `daemon::ServiceFiles` installs it.

use super::setup_service::{utf8, ServiceSpec, START, WRITTEN_BY_RHO};
use rho_daemon_link::daemon::xml_escape;

/// How often the task checks that the daemon runs: the shortest repetition
/// Task Scheduler takes (`Interval`, at least one minute, in its schema).
const REPETITION: &str = "<Repetition>\n\
     \x20       <Interval>PT1M</Interval>\n\
     \x20       <StopAtDurationEnd>false</StopAtDurationEnd>\n\
     \x20     </Repetition>";

/// A scheduled task's definition that runs `spec` as `user`, a SID: at that
/// user's login only, which a user may register for themselves without
/// elevation, and from its registration, as a logon trigger's repetition
/// starts only once a login fires it; then every minute.
/// With their own token at its limited level, so it reads the credential
/// store they do, at normal priority (`4`), which the daemon inherits, where
/// a task's default (`7`) is below normal. Under
/// `conhost --headless`, which opens no console window. Without a time
/// limit, and on battery too.
pub(super) fn scheduled_task(spec: &ServiceSpec, user: &str) -> anyhow::Result<String> {
    let user = xml_escape(user);
    let arguments = xml_escape(&format!("--headless {}", task_command_line(spec)?));
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n\
         <!-- {WRITTEN_BY_RHO} -->\n\
         <Task version=\"1.4\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n\
         \x20 <RegistrationInfo>\n\
         \x20   <Description>Keeps the rho daemon running</Description>\n\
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
         </Task>\n"
    ))
}

/// The command line the task's conhost runs: `spec`'s program, through
/// `cmd /c set …&&` only when it has variables to set,
/// as a task sets none of its own.
fn task_command_line(spec: &ServiceSpec) -> anyhow::Result<String> {
    let program = utf8(&spec.program)?;
    for value in
        std::iter::once(program).chain(spec.environment.iter().map(|(_, value)| value.as_str()))
    {
        // Task Scheduler expands `%NAME%`, cmd ends a quoted value at a
        // quote, and neither carries a line break.
        if value.contains(['"', '%', '\n', '\r']) {
            anyhow::bail!(
                "a scheduled task cannot run rho with {value:?}, which holds a quote, a percent sign or a line break"
            );
        }
    }
    let run = format!("{} {}", quoted(program), START.join(" "));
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

#[cfg(test)]
#[path = "setup_task_tests.rs"]
mod tests;
