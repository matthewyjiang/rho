//! What systemd's user manager, or launchd on macOS, says of a saved
//! service that runs. Changes nothing.

use std::{fs, io, path::Path, process::Command};

use serde_json::{Map, Value};

use super::{
    own_service::{launchd_target, own_service_enabled},
    service::user_manager_request,
};
use crate::daemon::{
    manager_request::ask,
    service::{RunningService, ServiceFiles, ServiceManager},
};

/// How the manager runs `service` now; `None` while it does not.
pub(in crate::daemon) fn running_service(
    service: &ServiceFiles,
) -> io::Result<Option<RunningService>> {
    let running = match service.manager {
        ServiceManager::Systemd => systemd(service)?,
        ServiceManager::Launchd => launchd(service)?,
        ServiceManager::TaskScheduler => None,
    };
    let Some((pid, foreign)) = running else {
        return Ok(None);
    };
    // A link leads to a file that something else keeps.
    let linked = !fs::symlink_metadata(&service.definition)?.is_file();
    Ok(Some(RunningService {
        pid: Some(pid),
        foreign_setting: linked.then(|| "its file is a link".to_owned()).or(foreign),
        starts_itself: own_service_enabled(service)?,
    }))
}

fn systemd(service: &ServiceFiles) -> io::Result<Option<(u32, Option<String>)>> {
    let shown = ask(user_manager_request("systemctl").args([
        "show",
        &service.unit,
        "--property=MainPID,DropInPaths,FragmentPath,KillMode,Restart",
    ]))?;
    let shown = succeeded("systemctl show", shown)?;
    let Some(pid) = property(&shown, "MainPID").and_then(running_pid) else {
        return Ok(None);
    };
    let foreign = foreign_in_unit(&service.read()?)
        .or_else(|| foreign_in_effect(&shown, &service.definition));
    Ok(Some((pid, foreign)))
}

fn running_pid(shown: &str) -> Option<u32> {
    shown.parse().ok().filter(|pid| *pid != 0)
}

/// The value `systemctl show` printed for `name`.
fn property<'a>(shown: &'a str, name: &str) -> Option<&'a str> {
    shown
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
}

/// The first setting in effect, by `systemctl show`, that rho's service
/// would not have. Without `KillMode=process` a stop of the service ends
/// the daemon it started, and without `Restart=always` it does not come back
/// after it found another rho on its address.
fn foreign_in_effect(shown: &str, definition: &Path) -> Option<String> {
    let property = |name| property(shown, name).unwrap_or_default();
    // One in `service.d`, as Fedora has, is every service's, and rho's too.
    let for_all = |drop_in: &&str| {
        let dir = Path::new(drop_in).parent().and_then(Path::file_name);
        dir.is_some_and(|dir| dir == "service.d")
    };
    let mut drop_ins = property("DropInPaths").split_whitespace();
    if let Some(drop_in) = drop_ins.find(|drop_in| !for_all(drop_in)) {
        return Some(drop_in.to_owned());
    }
    let fragment = property("FragmentPath");
    if Path::new(fragment) != definition {
        return Some(fragment.to_owned());
    }
    [("KillMode", "process"), ("Restart", "always")]
        .into_iter()
        .find(|(name, wanted)| property(name) != *wanted)
        .map(|(name, _)| format!("{name}={}", property(name)))
}

/// The first setting in the text of a unit that rho does not know it can take
/// over, by its name: its value may be a secret.
fn foreign_in_unit(text: &str) -> Option<String> {
    let mut section = "";
    let mut lines = text.lines();
    while let Some(whole) = lines.next() {
        let line = whole.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if line.starts_with('[') {
            section = line;
            continue;
        }
        let (name, value) = line.split_once('=').unwrap_or((line, ""));
        let (name, value) = (name.trim(), value.trim());
        let known = match (section, name) {
            ("[Unit]", "Description" | "Documentation") => true,
            ("[Unit]", "After" | "Wants") => value
                .split_whitespace()
                .all(|unit| matches!(unit, "network.target" | "network-online.target")),
            ("[Unit]", "StartLimitIntervalSec" | "StartLimitBurst") => true,
            ("[Service]", "ExecStart" | "Environment" | "RestartSec") => true,
            // Compared as they are in effect.
            ("[Service]", "KillMode" | "Restart") => true,
            ("[Service]", "Type") => matches!(value, "simple" | "exec"),
            ("[Install]", "WantedBy") => value == "default.target",
            _ => false,
        };
        if !known {
            return Some(name.to_owned());
        }
        // The rest of a value that goes on over the next lines.
        let mut goes_on = whole.ends_with('\\');
        while goes_on {
            goes_on = lines.next().is_some_and(|line| {
                line.ends_with('\\') || line.trim_start().starts_with(['#', ';'])
            });
        }
    }
    None
}

fn launchd(service: &ServiceFiles) -> io::Result<Option<(u32, Option<String>)>> {
    let target = launchd_target(service);
    let printed = ask(Command::new("launchctl").args(["print", &target]))?;
    // It fails for an agent that is not loaded.
    if !printed.status.success() {
        return Ok(None);
    }
    let printed = String::from_utf8_lossy(&printed.stdout);
    let field = |name: &str| {
        printed
            .lines()
            .find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(" = "))
    };
    let Some(pid) = field("pid").and_then(running_pid) else {
        return Ok(None);
    };
    let loaded = field("path").unwrap_or_default();
    if Path::new(loaded) != service.definition {
        return Ok(Some((pid, Some(loaded.to_owned()))));
    }
    // launchd reads both of a list's formats, which only its own tool does
    // too.
    let list = ask(Command::new("plutil")
        .args(["-convert", "json", "-o", "-", "--"])
        .arg(&service.definition))?;
    let list = succeeded("plutil", list)?;
    // Without why it does not read, which can quote it.
    let list: Map<String, Value> = serde_json::from_str(&list)
        .map_err(|_| io::Error::other("the agent's file does not read as a property list"))?;
    Ok(Some((pid, foreign_in_agent(&list))))
}

/// The first key of an agent's property list that rho does not know it can
/// take over. Without `AbandonProcessGroup` a stop of the agent ends the
/// daemon it started, and without `KeepAlive` it does not come back after it
/// found another rho on its address.
fn foreign_in_agent(list: &Map<String, Value>) -> Option<String> {
    const TRUE: Value = Value::Bool(true);
    let needed = ["AbandonProcessGroup", "KeepAlive"]
        .into_iter()
        .find(|name| list.get(*name) != Some(&TRUE));
    if let Some(name) = needed {
        return Some(name.to_owned());
    }
    list.iter()
        .find(|(name, value)| match name.as_str() {
            "Label" | "ProgramArguments" | "EnvironmentVariables" => false,
            "StandardErrorPath" | "StandardOutPath" => false,
            "AbandonProcessGroup" | "KeepAlive" => false,
            "RunAtLoad" => **value != TRUE,
            _ => true,
        })
        .map(|(name, _)| name.clone())
}

fn succeeded(program: &str, output: std::process::Output) -> io::Result<String> {
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    Err(io::Error::other(format!(
        "`{program}` failed with {}",
        output.status
    )))
}

#[cfg(test)]
#[path = "saved_service_tests.rs"]
mod tests;
