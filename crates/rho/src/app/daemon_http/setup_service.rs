//! The service file `rho daemon bridge setup` writes to keep
//! `rho daemon serve --http` running across logouts and reboots: a systemd
//! user unit on Linux, a launchd agent on macOS, as `docs/daemon.md` shows
//! them, or on Windows the definition of a scheduled task that starts it
//! at this user's login and, every minute, again when it stopped
//! (`docs/bridge.md`). `daemon::Definition` renders it and
//! `daemon::ServiceFiles` installs it.

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use rho_protocol::BridgeUrl;
use serde::{Deserialize, Serialize};

use crate::daemon::{utf8, xml_escape, Definition, ServiceFiles, ServiceManager, TASK_FOLDER};

/// What every file setup writes says first, so setup and remove tell it
/// from a service saved by hand, which they leave alone.
pub(super) const WRITTEN_BY_SETUP: &str =
    "Written by `rho daemon bridge setup`, which rewrites it; `rho daemon bridge remove` removes it.";

/// What is saved under the bridge's service name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Installed {
    Absent,
    /// A file setup did not write, which setup, pair and remove leave alone.
    ByHand,
    /// The file setup wrote, as saved.
    BySetup(String),
}

impl Installed {
    /// What is saved at `service`'s definition. A file that cannot be read
    /// is an error, not an absent one.
    pub(super) fn of(service: &ServiceFiles) -> anyhow::Result<Self> {
        match service.read() {
            Ok(text) if text.contains(WRITTEN_BY_SETUP) => Ok(Self::BySetup(text)),
            Ok(_) => Ok(Self::ByHand),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::Absent),
            Err(error) => Err(error)
                .with_context(|| format!("could not read {}", service.definition.display())),
        }
    }

    /// Where `rho daemon bridge pair` pairs with the bridge: refused as
    /// [`NoPairWith::Unpairable`] unless setup installed it and recorded
    /// where, and as [`NoPairWith::Unreadable`] when that record does not
    /// parse.
    pub(super) fn pair_with(&self) -> Result<PairWith, NoPairWith> {
        match self {
            Self::Absent => Err(Unpairable::NotInstalled.into()),
            Self::ByHand => Err(Unpairable::ByHand.into()),
            Self::BySetup(text) => PairWith::read(text)
                .map_err(NoPairWith::Unreadable)?
                .ok_or(Unpairable::Unrecorded.into()),
        }
    }
}

#[cfg(target_os = "macos")]
impl Installed {
    /// The program the launchd agent setup installed runs.
    pub(super) fn program(&self) -> Option<PathBuf> {
        match self {
            Self::BySetup(text) => launchd_program(text),
            Self::Absent | Self::ByHand => None,
        }
    }
}

/// Why [`Installed::pair_with`] found nowhere to pair with.
#[derive(Debug, thiserror::Error)]
pub(super) enum NoPairWith {
    /// What is installed cannot be paired with: what to run instead.
    #[error(transparent)]
    Unpairable(#[from] Unpairable),
    /// Setup's record in the service file does not parse.
    #[error(transparent)]
    Unreadable(anyhow::Error),
}

/// Why `rho daemon bridge pair` cannot pair with what is installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum Unpairable {
    #[error("no bridge is installed; set one up with `rho daemon bridge setup`")]
    NotInstalled,
    #[error(
        "the bridge's service was saved by hand, so pair cannot tell where clients reach it; pair by hand with `rho daemon token rotate <name>`"
    )]
    ByHand,
    #[error(
        "the bridge was set up by an earlier rho, which did not record where clients reach it; run `rho daemon bridge setup` again"
    )]
    Unrecorded,
}

/// Where a client pairs with the bridge setup installed, and where the
/// bridge listens, so `rho daemon bridge pair` can check it accepts a new
/// token. Setup records it in the service file, which pair reads it from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PairWith {
    pub(super) url: BridgeUrl,
    pub(super) listen: SocketAddr,
}

/// What starts the comment that holds a [`PairWith`].
const PAIR_WITH: &str = "rho-bridge-pair ";

/// A [`PairWith`] as its comment holds it.
#[derive(Serialize, Deserialize)]
struct PairWithRecord {
    url: String,
    listen: SocketAddr,
}

impl PairWith {
    /// The comment's text: JSON with every `-` escaped, so an XML comment,
    /// which may not hold `--`, can carry any address.
    pub(super) fn record(&self) -> String {
        let record = PairWithRecord {
            url: self.url.to_string(),
            listen: self.listen,
        };
        let json = serde_json::to_string(&record).expect("strings and an address encode");
        // Only strings hold a `-`: the record has no numbers.
        format!("{PAIR_WITH}{}", json.replace('-', "\\u002d"))
    }

    /// What setup recorded in `text`, a service file it wrote; `None` for
    /// one written before setup recorded it.
    pub(super) fn read(text: &str) -> anyhow::Result<Option<Self>> {
        let Some(json) = text.lines().find_map(|line| {
            let line = line.trim();
            let comment = line
                .strip_prefix('#')
                .or_else(|| line.strip_prefix("<!--")?.strip_suffix("-->"))?;
            comment.trim().strip_prefix(PAIR_WITH)
        }) else {
            return Ok(None);
        };
        let record: PairWithRecord = serde_json::from_str(json)
            .context("the bridge's service file has a damaged pairing record")?;
        Ok(Some(Self {
            url: record
                .url
                .parse()
                .context("the bridge's service file has a damaged pairing record")?,
            listen: record.listen,
        }))
    }
}

/// What the service runs: the `rho` program, its arguments, and the
/// variables it runs with, and where clients pair with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ServiceSpec {
    pub(super) program: PathBuf,
    pub(super) args: Vec<String>,
    pub(super) environment: Vec<(String, String)>,
    pub(super) pair_with: PairWith,
}

/// The text of `service`'s definition file, which runs `spec`.
pub(super) fn render(
    service: &ServiceFiles,
    spec: &ServiceSpec,
    home: &Path,
) -> anyhow::Result<String> {
    match service.manager {
        ServiceManager::Systemd => {
            definition(spec).systemd_unit("After=network.target\n", SYSTEMD_SERVICE)
        }
        ServiceManager::Launchd => {
            definition(spec).launchd_plist(&service.unit, &launchd_settings(&launchd_log(home))?)
        }
        ServiceManager::TaskScheduler => definition(spec).scheduled_task(
            &crate::daemon::current_user_sid()
                .context("could not find this user's SID for the task")?,
        ),
    }
}

/// Where `service` logs, for a person to read.
pub(super) fn log_location(service: &ServiceFiles, home: &Path) -> String {
    match service.manager {
        ServiceManager::Systemd => format!("`journalctl --user -u {}`", service.unit),
        ServiceManager::Launchd => launchd_log(home).display().to_string(),
        // conhost --headless shows the bridge's output nowhere.
        ServiceManager::TaskScheduler => format!(
            "the task's last result, `schtasks /query /tn {TASK_FOLDER}{} /v /fo list`, and for the bridge's own errors run its command in a terminal",
            service.unit
        ),
    }
}

/// The command that starts the installed bridge as it is, unlike setup,
/// which also rotates its token.
pub(super) fn start_command(service: &ServiceFiles) -> String {
    match service.manager {
        ServiceManager::Systemd => format!("`systemctl --user start {}`", service.unit),
        ServiceManager::Launchd => format!("`launchctl kickstart gui/$UID/{}`", service.unit),
        ServiceManager::TaskScheduler => {
            format!("`schtasks /run /tn {TASK_FOLDER}{}`", service.unit)
        }
    }
}

/// The program the launchd agent `text`, as [`render`] writes it, runs:
/// its first `ProgramArguments` string.
#[cfg(any(target_os = "macos", test))]
pub(super) fn launchd_program(text: &str) -> Option<PathBuf> {
    let (_, arguments) = text.split_once("<key>ProgramArguments</key>")?;
    let (_, first) = arguments.split_once("<string>")?;
    let (escaped, _) = first.split_once("</string>")?;
    Some(PathBuf::from(crate::daemon::xml_unescape(escaped)))
}

/// The command that restarts the installed bridge as it is, so it reads
/// the credential store its config names now.
pub(super) fn restart_command(service: &ServiceFiles) -> String {
    match service.manager {
        ServiceManager::Systemd => format!("`systemctl --user restart {}`", service.unit),
        ServiceManager::Launchd => format!("`launchctl kickstart -k gui/$UID/{}`", service.unit),
        // Ending the task leaves a bridge that took over from it running.
        ServiceManager::TaskScheduler => format!(
            "`taskkill /f /pid <its pid>` and then `schtasks /run /tn {TASK_FOLDER}{}`",
            service.unit
        ),
    }
}

fn launchd_log(home: &Path) -> PathBuf {
    home.join("Library/Logs/rho-daemon-http.log")
}

/// What `spec` runs, for a definition's text.
fn definition(spec: &ServiceSpec) -> Definition<'static> {
    Definition {
        written_by: WRITTEN_BY_SETUP,
        record: Some(spec.pair_with.record()),
        description: "rho daemon HTTP WebSocket bridge",
        program: spec.program.clone(),
        args: spec.args.clone(),
        environment: spec.environment.clone(),
    }
}

/// `RestartSec`: an overlay's address can come up after `network.target`,
/// and systemd's default 100 ms reaches the start limit within a second
/// (`docs/daemon.md`, Running as a service).
const SYSTEMD_SERVICE: &str = "\
# Stop only the bridge. The daemon keeps running its turns.
KillMode=process
Restart=always
RestartSec=10
";

/// The launchd keys of the agent, as `docs/daemon.md` shows it, logging to
/// `log`.
fn launchd_settings(log: &Path) -> anyhow::Result<String> {
    Ok(format!(
        "\
\x20 <!-- Stop only the bridge. The daemon keeps running its turns. -->
  <key>AbandonProcessGroup</key>
  <true/>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>StandardErrorPath</key>
  <string>{}</string>
",
        xml_escape(utf8(log)?)
    ))
}

#[cfg(test)]
#[path = "setup_service_tests.rs"]
mod tests;
