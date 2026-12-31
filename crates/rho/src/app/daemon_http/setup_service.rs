//! The service that keeps Rho running: at login or boot, and every minute
//! after, it runs `rho daemon start`, which does nothing while the daemon
//! runs. So the daemon is started as any client starts it, no service
//! manager ends its turns, and which of them starts it does not matter. It
//! is a systemd user unit on Linux, a launchd agent on macOS and a scheduled
//! task on Windows (`setup_task`), under the name the bridge's service had,
//! which ran `rho daemon serve --http` and is still read here. Pure but for
//! the task's user: `daemon::ServiceFiles` installs it.

use std::{
    fmt::Write as _,
    net::SocketAddr,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use rho_protocol::BridgeUrl;
use serde::Deserialize;

use super::setup_task;
use rho_daemon_link::daemon::{
    xml_escape, xml_unescape, ServiceFiles, ServiceManager, TASK_FOLDER,
};

/// What every file rho writes says first, which tells it from a service
/// saved by hand, which rho leaves alone.
pub(super) const WRITTEN_BY_RHO: &str =
    "Written by `rho daemon service on`, which rewrites it; `rho daemon service off` removes it.";

/// What setup wrote first into the bridge's own service, before the daemon
/// served the bridge.
const WRITTEN_BY_BRIDGE_SETUP: &str = "Written by `rho daemon bridge setup`";

/// What is saved under the service's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Installed {
    Absent,
    /// A file rho did not write.
    ByHand,
    /// The bridge's own service, as an earlier setup saved it.
    Bridge(String),
    /// The service that keeps Rho running.
    Rho,
}

impl Installed {
    /// What is saved at `service`'s definition. A file that cannot be read
    /// is an error, not an absent one.
    pub(super) fn of(service: &ServiceFiles) -> anyhow::Result<Self> {
        match service.read() {
            Ok(text) if text.contains(WRITTEN_BY_RHO) => Ok(Self::Rho),
            Ok(text) if text.contains(WRITTEN_BY_BRIDGE_SETUP) => Ok(Self::Bridge(text)),
            Ok(_) => Ok(Self::ByHand),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::Absent),
            Err(error) => Err(error)
                .with_context(|| format!("could not read {}", service.definition.display())),
        }
    }

    /// The definition of the bridge's own service, if it is one.
    pub(super) fn bridge(&self) -> Option<&str> {
        match self {
            Self::Bridge(text) => Some(text),
            Self::Absent | Self::ByHand | Self::Rho => None,
        }
    }

    /// Where clients reach the bridge this is the service of: refused as
    /// [`NoPairWith::Unpairable`] unless setup installed it and recorded
    /// where, and as [`NoPairWith::Unreadable`] when that record does not
    /// parse.
    pub(super) fn pair_with(&self) -> Result<PairWith, NoPairWith> {
        match self {
            Self::Absent | Self::Rho => Err(Unpairable::NotInstalled.into()),
            Self::ByHand => Err(Unpairable::ByHand.into()),
            Self::Bridge(text) => PairWith::read(text)?.ok_or(Unpairable::Unrecorded.into()),
        }
    }
}

/// Why [`Installed::pair_with`] found nowhere to pair with.
#[derive(Debug, thiserror::Error)]
pub(super) enum NoPairWith {
    /// What is installed cannot be paired with: what to run instead.
    #[error(transparent)]
    Unpairable(#[from] Unpairable),
    /// The record, or an earlier setup's in the service file, does not parse.
    #[error(transparent)]
    Unreadable(#[from] anyhow::Error),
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

/// Where a client pairs with the bridge, and where the bridge listens, so
/// `rho daemon bridge pair` can check it accepts a new token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PairWith {
    pub(super) url: BridgeUrl,
    pub(super) listen: SocketAddr,
}

/// What starts the comment that holds a [`PairWith`] in the bridge's own
/// service.
const PAIR_WITH: &str = "rho-bridge-pair ";

/// A [`PairWith`] as its comment holds it.
#[derive(Deserialize)]
struct PairWithRecord {
    url: String,
    listen: SocketAddr,
}

impl PairWith {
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

/// The `Host` names the bridge whose own service rho wrote as `text` allows.
/// Each manager's file sets its arguments apart by quotes, spaces or tags.
pub(super) fn allowed_hosts(text: &str) -> Vec<String> {
    let mut words = text
        .split(|c: char| c.is_whitespace() || "\"<>&;".contains(c))
        .filter(|word| !matches!(*word, "" | "string" | "/string" | "quot"));
    let mut hosts = Vec::new();
    while words.by_ref().any(|word| word == "--allow-host") {
        hosts.extend(words.next().map(str::to_owned));
    }
    hosts
}

/// What the service runs `rho daemon start` with: the `rho` program and the
/// variables it sets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ServiceSpec {
    pub(super) program: PathBuf,
    pub(super) environment: Vec<(String, String)>,
}

/// What the service has `rho` do.
pub(super) const START: [&str; 2] = ["daemon", "start"];

/// The text of `service`'s definition file, which runs `spec`.
pub(super) fn render(
    service: &ServiceFiles,
    spec: &ServiceSpec,
    home: &Path,
) -> anyhow::Result<String> {
    match service.manager {
        ServiceManager::Systemd => systemd_unit(spec),
        ServiceManager::Launchd => launchd_plist(service.unit, spec, &launchd_log(home)),
        ServiceManager::TaskScheduler => setup_task::scheduled_task(
            spec,
            &rho_daemon_link::daemon::current_user_sid()
                .context("could not find this user's SID for the task")?,
        ),
    }
}

/// The program `text`, a definition [`render`] wrote for `manager`, runs.
pub(super) fn program(manager: ServiceManager, text: &str) -> Option<PathBuf> {
    let (open, close) = match manager {
        ServiceManager::Systemd => ("\"", "\" daemon start"),
        ServiceManager::Launchd => ("<string>", "</string>\n    <string>daemon</string>"),
        ServiceManager::TaskScheduler => ("&quot;", "&quot; daemon start"),
    };
    let (_, program) = text.split_once(close)?.0.rsplit_once(open)?;
    Some(unescape(manager, program).into())
}

/// The `RHO_HOME` that `text`, a definition [`render`] wrote for `manager`,
/// sets, if it sets one: rho takes an empty one as unset.
pub(super) fn rho_home(manager: ServiceManager, text: &str) -> Option<PathBuf> {
    let (open, close) = match manager {
        ServiceManager::Systemd => ("\"RHO_HOME=", "\"\n"),
        ServiceManager::Launchd => ("<key>RHO_HOME</key>\n    <string>", "</string>"),
        ServiceManager::TaskScheduler => ("&quot;RHO_HOME=", "&quot;&amp;&amp;"),
    };
    let (home, _) = text.split_once(open)?.1.split_once(close)?;
    (!home.is_empty()).then(|| unescape(manager, home).into())
}

/// `escaped`, from a definition [`render`] wrote for `manager`, as it was.
fn unescape(manager: ServiceManager, escaped: &str) -> String {
    if manager != ServiceManager::Systemd {
        return xml_unescape(escaped);
    }
    // Each `\` and `%` is doubled, and a quote follows a `\`.
    let mut chars = escaped.chars();
    std::iter::from_fn(|| match chars.next()? {
        '\\' | '%' => chars.next(),
        c => Some(c),
    })
    .collect()
}

/// Where `service` logs, for a person to read.
pub(super) fn log_location(service: &ServiceFiles, home: &Path) -> String {
    match service.manager {
        ServiceManager::Systemd => format!("`journalctl --user -u {}`", service.unit),
        ServiceManager::Launchd => launchd_log(home).display().to_string(),
        // conhost --headless shows its output nowhere.
        ServiceManager::TaskScheduler => format!(
            "the task's last result, `schtasks /query /tn {TASK_FOLDER}{} /v /fo list`",
            service.unit
        ),
    }
}

fn launchd_log(home: &Path) -> PathBuf {
    home.join("Library/Logs/rho-daemon-http.log")
}

/// The systemd user unit, with every value quoted so systemd reads it back as
/// written.
fn systemd_unit(spec: &ServiceSpec) -> anyhow::Result<String> {
    let program = utf8(&spec.program)?;
    // systemd refuses these in the executable's path, escaped or not, and
    // expands no variables there (checked against systemd 249).
    if program.contains(['"', '\'', '\\']) {
        anyhow::bail!(
            "systemd cannot run {program}: its path holds a quote or a backslash; install rho elsewhere"
        );
    }
    let mut unit = format!(
        "# {WRITTEN_BY_RHO}\n\
         [Unit]\n\
         Description=Keeps the rho daemon running\n\
         \n\
         [Service]\n\
         Type=exec\n\
         ExecStart=\"{}\" {}\n",
        program.replace('%', "%%"),
        START.join(" ")
    );
    for (name, value) in &spec.environment {
        let assignment = systemd_escape(&format!("{name}={value}"));
        let _ = writeln!(unit, "Environment=\"{assignment}\"");
    }
    // Neither the command's line nor systemd's own fill the journal once a
    // minute; what the command warns of still shows.
    unit.push_str(
        "StandardOutput=null\n\
         SyslogLevel=warning\n\
         LogLevelMax=notice\n\
         # The daemon it started runs on.\n\
         KillMode=process\n\
         # Checks again every minute.\n\
         Restart=always\n\
         RestartSec=60\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
    );
    Ok(unit)
}

/// Escapes `value` for a double-quoted systemd setting: backslashes and
/// quotes, and `%` specifiers.
fn systemd_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '%' => escaped.push_str("%%"),
            '\n' => escaped.push_str("\\n"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// The launchd agent `label`, logging to `log`.
fn launchd_plist(label: &str, spec: &ServiceSpec, log: &Path) -> anyhow::Result<String> {
    let mut plist = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <!-- {WRITTEN_BY_RHO} -->\n\
         <plist version=\"1.0\">\n\
         <dict>\n"
    );
    let _ = writeln!(plist, "  <key>Label</key>\n  <string>{label}</string>");
    plist.push_str("  <key>ProgramArguments</key>\n  <array>\n");
    for arg in std::iter::once(utf8(&spec.program)?).chain(START) {
        let _ = writeln!(plist, "    <string>{}</string>", xml_escape(arg));
    }
    plist.push_str("  </array>\n  <key>EnvironmentVariables</key>\n  <dict>\n");
    for (name, value) in &spec.environment {
        let _ = writeln!(
            plist,
            "    <key>{}</key>\n    <string>{}</string>",
            xml_escape(name),
            xml_escape(value)
        );
    }
    plist.push_str(
        "  </dict>\n\
         \x20 <!-- The daemon it started runs on. -->\n\
         \x20 <key>AbandonProcessGroup</key>\n  <true/>\n\
         \x20 <key>RunAtLoad</key>\n  <true/>\n\
         \x20 <!-- Checks again every minute. -->\n\
         \x20 <key>StartInterval</key>\n  <integer>60</integer>\n\
         \x20 <key>ProcessType</key>\n  <string>Interactive</string>\n",
    );
    let _ = writeln!(
        plist,
        "  <key>StandardErrorPath</key>\n  <string>{}</string>\n</dict>\n</plist>",
        xml_escape(utf8(log)?)
    );
    Ok(plist)
}

pub(super) fn utf8(path: &Path) -> anyhow::Result<&str> {
    path.to_str().with_context(|| {
        format!(
            "{} is not UTF-8, which a service file cannot hold",
            path.display()
        )
    })
}

#[cfg(test)]
#[path = "setup_service_tests.rs"]
pub(super) mod tests;
