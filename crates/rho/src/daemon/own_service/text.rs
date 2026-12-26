//! The definition of rho's own service, and what rho reads back from it.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use super::process;
use crate::daemon::{
    platform,
    service::{ServiceFiles, ServiceManager},
    spawn_env::{daemon_environment, test_environment},
    utf8, DaemonPaths, Definition,
};

/// What the file says first, so rho never changes one saved by hand.
const WRITTEN_BY: &str =
    "Written by `rho daemon service on`, which rewrites it; `rho daemon service off` removes it.";

/// What starts the comment that holds a [`Record`].
const RECORD: &str = "rho-service ";

/// What rho reads back from the definition, whichever manager's it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Record {
    /// The rho the service runs.
    pub(super) program: PathBuf,
    /// Turned off while the daemon ran in the service: the file stays until
    /// that daemon ends, as its settings decide what ends with it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) off: bool,
}

/// What is saved under the service's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Saved {
    Absent,
    /// A file rho did not write, which it leaves alone.
    ByHand,
    Ours {
        record: Record,
        text: String,
    },
}

impl Saved {
    pub(super) fn of(service: &ServiceFiles) -> anyhow::Result<Self> {
        match service.read() {
            Ok(text) => Ok(match read_record(&text) {
                Some(record) => Self::Ours { record, text },
                None => Self::ByHand,
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::Absent),
            Err(error) => Err(error)
                .with_context(|| format!("could not read {}", service.definition.display())),
        }
    }
}

impl Record {
    /// The comment's text: JSON with every `-` escaped, which only strings
    /// hold, as an XML comment may not hold `--`.
    fn comment(&self) -> anyhow::Result<String> {
        let json = serde_json::to_string(self).context("the rho executable's path is not UTF-8")?;
        Ok(format!("{RECORD}{}", json.replace('-', "\\u002d")))
    }
}

/// The record in `text`, if rho wrote it.
fn read_record(text: &str) -> Option<Record> {
    if !text.contains(WRITTEN_BY) {
        return None;
    }
    text.lines()
        .find_map(|line| serde_json::from_str(record_comment(line)?.strip_prefix(RECORD)?).ok())
}

/// The text of the comment on `line`, if it is a record's.
fn record_comment(line: &str) -> Option<&str> {
    let line = line.trim();
    line.strip_prefix('#')
        .or_else(|| line.strip_prefix("<!--")?.strip_suffix("-->"))
        .map(str::trim)
        .filter(|comment| comment.starts_with(RECORD))
}

/// `text` with its record saying the service is off.
pub(super) fn turned_off(text: &str, record: &Record) -> anyhow::Result<String> {
    let off = Record {
        off: true,
        ..record.clone()
    };
    // Another rho may have written the record with more in it.
    let comment = text
        .lines()
        .find_map(record_comment)
        .context("the service file does not say what rho wrote")?;
    Ok(text.replacen(comment, &off.comment()?, 1))
}

/// The definition for `service`, which runs the daemon of `rho_home` from
/// `program`, with what an auto-started daemon keeps of `inherited`.
pub(super) fn render(
    service: &ServiceFiles,
    program: &Path,
    rho_home: &Path,
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
) -> anyhow::Result<String> {
    let kept = match service.manager {
        ServiceManager::Systemd | ServiceManager::Launchd => daemon_environment(inherited),
        // A task runs with the user's own environment.
        ServiceManager::TaskScheduler => test_environment(inherited),
    };
    let mut own = vec![("RHO_HOME".into(), rho_home.as_os_str().to_owned())];
    // systemd would give the daemon an `XDG_RUNTIME_DIR` it did not have,
    // and with it another socket than its clients look for.
    let names_runtime_dir = |(name, _): &(OsString, OsString)| {
        name == DaemonPaths::RUNTIME_ENV || name == "XDG_RUNTIME_DIR"
    };
    if service.manager == ServiceManager::Systemd && !kept.iter().any(names_runtime_dir) {
        own.push((DaemonPaths::RUNTIME_ENV.into(), OsString::new()));
    }
    // Nor may it find its own file elsewhere than where this process saves
    // it, should a login give systemd an `XDG_CONFIG_HOME` later.
    let unset = if kept.iter().any(|(name, _)| name == "XDG_CONFIG_HOME") {
        ""
    } else {
        "UnsetEnvironment=XDG_CONFIG_HOME\n"
    };
    let environment = kept
        .into_iter()
        .chain(own)
        .map(|(name, value)| {
            // Named without its value, which may be a secret.
            let name = name.to_string_lossy().into_owned();
            let value = value
                .into_string()
                .map_err(|_| anyhow::anyhow!("{name} is not UTF-8"))?;
            Ok((name, value))
        })
        .chain([Ok(process::assignment())])
        .collect::<anyhow::Result<Vec<_>>>()?;
    let record = Record {
        program: program.to_owned(),
        off: false,
    };
    let definition = Definition {
        written_by: WRITTEN_BY,
        record: Some(record.comment()?),
        description: "rho daemon",
        program: program.to_owned(),
        args: vec!["daemon".to_owned(), "run".to_owned()],
        environment,
    };
    match service.manager {
        ServiceManager::Systemd => definition.systemd_unit(
            &systemd_unit(program)?,
            &format!("{unset}{SYSTEMD_SERVICE}"),
        ),
        ServiceManager::Launchd => definition.launchd_plist(&service.unit, LAUNCHD_SETTINGS),
        ServiceManager::TaskScheduler => definition.scheduled_task(
            &platform::current_user_sid().context("could not find this user's SID for the task")?,
        ),
    }
}

/// systemd never gives up on the daemon, except while there is no `program`
/// to run, as after someone deleted rho: it would try every second for good.
fn systemd_unit(program: &Path) -> anyhow::Result<String> {
    // `%` starts a specifier.
    let program = utf8(program)?.replace('%', "%%");
    Ok(format!(
        "ConditionFileIsExecutable={program}\nStartLimitIntervalSec=0\n"
    ))
}

/// With no output of its own the daemon logs to its file, as one a client
/// starts does. `rho daemon stop` exits with success, so it stays stopped.
const SYSTEMD_SERVICE: &str = "\
Type=exec
StandardOutput=null
StandardError=null
# What a session started goes on when the daemon ends or something runs out of memory.
KillMode=process
OOMPolicy=continue
Restart=on-failure
RestartSec=1
";

const LAUNCHD_SETTINGS: &str = "\
\x20 <key>RunAtLoad</key>
  <true/>
  <!-- `rho daemon stop` exits with success, so it stays stopped. -->
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <!-- launchd throttles the CPU and I/O of an agent with no type. -->
  <key>ProcessType</key>
  <string>Interactive</string>
  <!-- What a session started goes on when the daemon ends. -->
  <key>AbandonProcessGroup</key>
  <true/>
";

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
