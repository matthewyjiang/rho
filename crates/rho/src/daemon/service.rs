//! The service files `docs/daemon.md` has a user save for
//! `rho mcp serve --http` and `rho daemon serve --http`, where each service
//! manager keeps a definition, and how it is encoded. rho's own service,
//! which keeps the daemon running, is `own_service`'s. `rho doctor` reports them and `rho uninstall` removes
//! them (#1666). On Windows the file is the task definition
//! `rho daemon bridge setup` registers the bridge's scheduled task from.
//!
//! Finding them reads files only, so it also answers where no user service
//! manager can be asked, as in an SSH login without a session bus. Each is
//! looked for on every platform, as the other's file is simply not there.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use super::platform;

/// The systemd user unit `docs/daemon.md` has you save for `rho mcp serve --http`.
pub(crate) const SYSTEMD_UNIT: &str = "rho-mcp.service";
/// The systemd user unit `docs/daemon.md` has you save for `rho daemon serve --http`.
pub(crate) const DAEMON_HTTP_SYSTEMD_UNIT: &str = "rho-daemon-http.service";
/// The launchd label of `rho mcp serve --http` on macOS.
pub(crate) const LAUNCHD_LABEL: &str = "dev.rho.mcp";
/// The launchd label of `rho daemon serve --http` on macOS.
pub(crate) const DAEMON_HTTP_LAUNCHD_LABEL: &str = "dev.rho.daemon-http";
/// The Task Scheduler folder of rho's scheduled tasks on Windows.
pub(crate) const TASK_FOLDER: &str = "\\rho\\";
/// The name of the scheduled task of `rho daemon serve --http` on Windows,
/// in [`TASK_FOLDER`].
pub(crate) const DAEMON_HTTP_TASK: &str = "rho-daemon-http";

/// What a manager that keeps its own copy of a definition, as Task
/// Scheduler does, is told to do with the saved one as it starts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::daemon) enum Registration {
    /// Take it, replacing any copy: it was just written.
    Replace,
    /// Take it only when it holds none, as it may from earlier.
    IfAbsent,
}

const SYSTEMD_UNITS: [&str; 2] = [SYSTEMD_UNIT, DAEMON_HTTP_SYSTEMD_UNIT];
const LAUNCHD_LABELS: [&str; 2] = [LAUNCHD_LABEL, DAEMON_HTTP_LAUNCHD_LABEL];

/// Escapes `value` for XML text: a launchd property list's `<string>` or
/// `<key>`, or a task definition's.
pub(crate) fn xml_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// Undoes [`xml_escape`], `&amp;` last so it makes no new escapes.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn xml_unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// What runs a saved service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServiceManager {
    Systemd,
    Launchd,
    /// Windows' Task Scheduler, which runs a task this user registered
    /// from its definition file, as a logon task of their own.
    TaskScheduler,
}

/// One saved service, under the name the docs give it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ServiceFiles {
    pub(crate) manager: ServiceManager,
    /// Unit name (`rho-mcp.service`, `rho-daemon-http.service`), launchd
    /// label (`dev.rho.mcp`, `dev.rho.daemon-http`), or task name
    /// (`rho-daemon-http`).
    pub(crate) unit: String,
    /// The unit, the agent's property list, or the task's definition.
    pub(crate) definition: PathBuf,
    /// The links that make a target start the unit, which
    /// `systemctl --user enable` creates. launchd and Task Scheduler have
    /// none.
    pub(crate) enabled_by: Vec<PathBuf>,
}

/// The services saved in `home`, systemd units, then launchd agents, then
/// scheduled tasks.
/// `xdg_config_home` is `XDG_CONFIG_HOME`; a relative value is invalid there
/// and is ignored.
pub(crate) fn find_services(home: &Path, xdg_config_home: Option<PathBuf>) -> Vec<ServiceFiles> {
    let xdg_config_home = xdg_config_home.as_deref();
    let systemd = SYSTEMD_UNITS.map(|unit| (ServiceManager::Systemd, unit));
    let launchd = LAUNCHD_LABELS.map(|label| (ServiceManager::Launchd, label));
    // `rho mcp serve --http` has no task: the docs save none for it.
    let task = (ServiceManager::TaskScheduler, DAEMON_HTTP_TASK);
    systemd
        .into_iter()
        .chain(launchd)
        .chain([task])
        .map(|(manager, unit)| ServiceFiles::locate(manager, unit, home, xdg_config_home))
        .filter(|service| service.definition.exists())
        .collect()
}

fn systemd_user_dir(home: &Path, xdg_config_home: Option<&Path>) -> PathBuf {
    xdg_config_home
        .filter(|dir| dir.is_absolute())
        .map_or_else(|| home.join(".config"), Path::to_path_buf)
        .join("systemd/user")
}

/// How its manager runs a saved service now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunningService {
    /// Its main process; `None` where the manager does not say, as Task
    /// Scheduler does not.
    pub(crate) pid: Option<u32>,
    /// The first thing about it that rho's own service would lose, as a
    /// person reads it. Never a value that could be a secret.
    pub(crate) foreign_setting: Option<String>,
    /// Whether its definition is a link, to a file that something else keeps.
    pub(crate) linked: bool,
    /// Whether the manager starts it at login or boot.
    pub(crate) starts_itself: bool,
}

impl ServiceFiles {
    /// How its manager runs it now; `None` while it does not. Task Scheduler
    /// does not tell, so there it is any task that is enabled. Changes
    /// nothing. Blocking.
    pub(crate) fn running(&self) -> io::Result<Option<RunningService>> {
        platform::running_service(self)
    }

    /// Where `manager` keeps `unit`, a unit name or launchd label, in `home`,
    /// whether or not it is saved; see [`find_services`] for
    /// `xdg_config_home`.
    pub(in crate::daemon) fn locate(
        manager: ServiceManager,
        unit: &str,
        home: &Path,
        xdg_config_home: Option<&Path>,
    ) -> Self {
        let (definition, enabled_by) = match manager {
            ServiceManager::Systemd => {
                let units = systemd_user_dir(home, xdg_config_home);
                // A target's `.wants` or `.requires` directory links to the
                // unit. The link's target may be anywhere, so only its own
                // existence counts.
                let mut enabled_by: Vec<PathBuf> = fs::read_dir(&units)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|dir| {
                        dir.extension().is_some_and(|extension| {
                            extension == "wants" || extension == "requires"
                        })
                    })
                    .map(|dir| dir.join(unit))
                    .filter(|link| link.symlink_metadata().is_ok())
                    .collect();
                enabled_by.sort();
                (units.join(unit), enabled_by)
            }
            ServiceManager::Launchd => (
                home.join("Library/LaunchAgents")
                    .join(format!("{unit}.plist")),
                Vec::new(),
            ),
            ServiceManager::TaskScheduler => (
                home.join("AppData")
                    .join("Local")
                    .join("rho")
                    .join(format!("{unit}.xml")),
                Vec::new(),
            ),
        };
        Self {
            manager,
            unit: unit.to_owned(),
            definition,
            enabled_by,
        }
    }

    /// The service of `rho daemon serve --http` under `manager`, saved or
    /// not, as `rho daemon bridge setup` installs it.
    pub(crate) fn daemon_http(
        manager: ServiceManager,
        home: &Path,
        xdg_config_home: Option<&Path>,
    ) -> Self {
        let unit = match manager {
            ServiceManager::Systemd => DAEMON_HTTP_SYSTEMD_UNIT,
            ServiceManager::Launchd => DAEMON_HTTP_LAUNCHD_LABEL,
            ServiceManager::TaskScheduler => DAEMON_HTTP_TASK,
        };
        Self::locate(manager, unit, home, xdg_config_home)
    }

    /// Whether it is the service the docs have a person save for
    /// `rho mcp serve --http`.
    pub(crate) fn runs_mcp_server(&self) -> bool {
        self.unit == SYSTEMD_UNIT || self.unit == LAUNCHD_LABEL
    }

    /// The saved definition's text; `NotFound` when none is saved.
    pub(crate) fn read(&self) -> io::Result<String> {
        let bytes = fs::read(&self.definition)?;
        match self.manager {
            ServiceManager::Systemd | ServiceManager::Launchd => String::from_utf8(bytes)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
            ServiceManager::TaskScheduler => utf16_text(&bytes),
        }
    }

    /// Writes `text` as the definition, whole and readable only by this
    /// user: it holds what they set for the daemon, a proxy's password say.
    pub(in crate::daemon) fn save_private(&self, text: &str) -> io::Result<()> {
        if let Some(dir) = self.definition.parent() {
            fs::create_dir_all(dir)?;
        }
        crate::config_writer::write_bytes_atomically(&self.definition, &self.encoded(text))
    }

    /// `text` as the manager reads a definition.
    fn encoded(&self, text: &str) -> Vec<u8> {
        match self.manager {
            ServiceManager::Systemd | ServiceManager::Launchd => text.as_bytes().to_vec(),
            // What `schtasks /create /xml` reads, as its own `/query /xml`
            // writes it.
            ServiceManager::TaskScheduler => utf16_bytes(text),
        }
    }

    /// Writes `text` as the service's definition and has its manager start
    /// it now and at every login, from that definition. Stop an earlier
    /// one first: systemd and launchd keep one that runs, where Task
    /// Scheduler takes the new one in its place, ending the old task's
    /// process but not a bridge that took over from it, which the caller
    /// ends.
    pub(crate) fn install(&self, text: &str) -> io::Result<()> {
        if let Some(dir) = self.definition.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&self.definition, self.encoded(text))?;
        self.start_with(Registration::Replace)
    }

    /// Has the manager read the saved service's definition again, in case
    /// an earlier write was never loaded, and start it, now and at every
    /// login, unless it runs already.
    pub(crate) fn start(&self) -> io::Result<()> {
        self.start_with(Registration::IfAbsent)
    }

    fn start_with(&self, registration: Registration) -> io::Result<()> {
        platform::reload_services(self.manager)?;
        platform::start_service(self.manager, &self.unit, &self.definition, registration)
    }

    /// Every file of the service, the links before what they point to.
    pub(crate) fn paths(&self) -> impl Iterator<Item = &Path> {
        self.enabled_by
            .iter()
            .chain([&self.definition])
            .map(PathBuf::as_path)
    }

    /// Asks the service's manager to stop it and no longer start it, so
    /// nothing runs a `rho` that is about to be removed. Task Scheduler
    /// ends only the process the task started, not one that took over from
    /// it, which the caller ends itself. Fails when the manager cannot be
    /// asked or refuses; the files can be deleted all the same, and the
    /// error says what is left to do by hand.
    pub(crate) fn stop(&self) -> io::Result<()> {
        platform::stop_service(self.manager, &self.unit)
    }

    /// Has its manager begin to stop it and leaves it enabled, so it starts
    /// again with the next login or boot. Its address is free once it ended,
    /// or before. One that does not run is no error. As with [`Self::stop`],
    /// Task Scheduler leaves a bridge that took over running.
    pub(crate) fn pause(&self) -> io::Result<()> {
        platform::pause_service(self.manager, &self.unit)
    }

    /// Undoes [`Self::retire`]: has the manager start the saved service at
    /// the next login or boot, and not now, where it can tell the two apart,
    /// as Task Scheduler can't.
    pub(crate) fn enable(&self) -> io::Result<()> {
        platform::reload_services(self.manager)?;
        platform::enable_service(self.manager, &self.unit, &self.definition)
    }

    /// Ends the service for good: stops it, has its manager no longer start
    /// it, and deletes its files. Fails with the files still there where the
    /// manager refuses.
    pub(crate) fn retire(&self) -> io::Result<()> {
        // Gone already, where an earlier try broke off.
        if self.definition.exists() {
            match self.manager {
                // Its stop fails for an agent that is not loaded.
                ServiceManager::Launchd => self.pause()?,
                ServiceManager::Systemd | ServiceManager::TaskScheduler => self.stop()?,
            }
        }
        self.delete()?;
        if let Err(error) = self.forget() {
            tracing::warn!(service = %self.unit, %error, "the service manager still lists a service that is gone");
        }
        Ok(())
    }

    /// Has the manager forget the service once its files are deleted, so it
    /// is not left listed as `not-found`.
    pub(crate) fn forget(&self) -> io::Result<()> {
        platform::reload_services(self.manager)
    }

    /// Deletes the service's files. One already gone is not an error: the
    /// manager removes the links itself as it disables the unit.
    pub(crate) fn delete(&self) -> io::Result<()> {
        for path in self.paths() {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

/// `text` as UTF-16 little-endian with a byte order mark.
fn utf16_bytes(text: &str) -> Vec<u8> {
    [0xFEFF_u16]
        .into_iter()
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// What [`utf16_bytes`] wrote.
fn utf16_text(bytes: &[u8]) -> io::Result<String> {
    let invalid = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_owned());
    let units = bytes
        .strip_prefix(&[0xFF, 0xFE])
        .ok_or_else(|| invalid("not UTF-16 little-endian with a byte order mark"))?;
    let (units, odd) = units.as_chunks::<2>();
    if !odd.is_empty() {
        return Err(invalid("an odd number of UTF-16 bytes"));
    }
    let units: Vec<u16> = units.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
    String::from_utf16(&units).map_err(|error| invalid(&error.to_string()))
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
