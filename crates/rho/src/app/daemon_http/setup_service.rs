//! The service file `rho daemon bridge setup` writes to keep
//! `rho daemon serve --http` running across logouts and reboots: a systemd
//! user unit on Linux, a launchd agent on macOS, as `docs/daemon.md` shows
//! them. Pure: `daemon::ServiceFiles` installs it.

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
};

use anyhow::Context as _;

use crate::daemon::{ServiceFiles, ServiceManager};

/// What every file setup writes says first, so setup and remove tell it
/// from a service saved by hand, which they leave alone.
const WRITTEN_BY_SETUP: &str =
    "Written by `rho daemon bridge setup`, which rewrites it; `rho daemon bridge remove` removes it.";

/// Whether `text`, a saved service file, is one setup wrote.
pub(super) fn written_by_setup(text: &str) -> bool {
    text.contains(WRITTEN_BY_SETUP)
}

/// What the service runs: the `rho` program, its arguments, and the
/// variables it runs with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ServiceSpec {
    pub(super) program: PathBuf,
    pub(super) args: Vec<String>,
    pub(super) environment: Vec<(String, String)>,
}

/// The text of `service`'s definition file, which runs `spec`.
pub(super) fn render(
    service: &ServiceFiles,
    spec: &ServiceSpec,
    home: &Path,
) -> anyhow::Result<String> {
    match service.manager {
        ServiceManager::Systemd => systemd_unit(spec),
        ServiceManager::Launchd => launchd_plist(service.unit, spec, &launchd_log(home)),
    }
}

/// Where `service` logs, for a person to read.
pub(super) fn log_location(service: &ServiceFiles, home: &Path) -> String {
    match service.manager {
        ServiceManager::Systemd => format!("`journalctl --user -u {}`", service.unit),
        ServiceManager::Launchd => launchd_log(home).display().to_string(),
    }
}

fn launchd_log(home: &Path) -> PathBuf {
    home.join("Library/Logs/rho-daemon-http.log")
}

/// A systemd user unit, as `docs/daemon.md` shows it, with every value
/// quoted so systemd reads it back as written.
fn systemd_unit(spec: &ServiceSpec) -> anyhow::Result<String> {
    let program = utf8(&spec.program)?;
    // systemd refuses these in the executable's path, escaped or not, and
    // expands no variables there (checked against systemd 249).
    if program.contains(['"', '\'', '\\']) {
        anyhow::bail!(
            "systemd cannot run {program}: its path holds a quote or a backslash; install rho elsewhere"
        );
    }
    let exec: Vec<String> = std::iter::once(program.replace('%', "%%"))
        .chain(
            spec.args
                .iter()
                .map(|arg| systemd_escape(arg, /*expands_variables*/ true)),
        )
        .map(|arg| format!("\"{arg}\""))
        .collect();
    let mut unit = format!(
        "# {WRITTEN_BY_SETUP}\n\
         [Unit]\n\
         Description=rho daemon HTTP WebSocket bridge\n\
         After=network.target\n\
         \n\
         [Service]\n",
    );
    let _ = writeln!(unit, "ExecStart={}", exec.join(" "));
    for (name, value) in &spec.environment {
        let assignment =
            systemd_escape(&format!("{name}={value}"), /*expands_variables*/ false);
        let _ = writeln!(unit, "Environment=\"{assignment}\"");
    }
    // `RestartSec`: an overlay's address can come up after `network.target`,
    // and systemd's default 100 ms reaches the start limit within a second
    // (`docs/daemon.md`, Running as a service).
    unit.push_str(
        "# Stop only the bridge. The daemon keeps running its turns.\n\
         KillMode=process\n\
         Restart=always\n\
         RestartSec=10\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
    );
    Ok(unit)
}

/// Escapes `value` for a double-quoted systemd setting: backslashes and
/// quotes, `%` specifiers, and, where the setting expands them, `$`
/// variables.
fn systemd_escape(value: &str, expands_variables: bool) -> String {
    let mut escaped = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '%' => escaped.push_str("%%"),
            '$' if expands_variables => escaped.push_str("$$"),
            '\n' => escaped.push_str("\\n"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// The launchd agent `label`, as `docs/daemon.md` shows it, logging to `log`.
fn launchd_plist(label: &str, spec: &ServiceSpec, log: &Path) -> anyhow::Result<String> {
    let mut plist = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <!-- {WRITTEN_BY_SETUP} -->\n\
         <plist version=\"1.0\">\n\
         <dict>\n",
    );
    let _ = writeln!(plist, "  <key>Label</key>\n  <string>{label}</string>");
    plist.push_str("  <key>ProgramArguments</key>\n  <array>\n");
    for arg in std::iter::once(utf8(&spec.program)?).chain(spec.args.iter().map(String::as_str)) {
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
         \x20 <!-- Stop only the bridge. The daemon keeps running its turns. -->\n\
         \x20 <key>AbandonProcessGroup</key>\n  <true/>\n\
         \x20 <key>RunAtLoad</key>\n  <true/>\n\
         \x20 <key>KeepAlive</key>\n  <true/>\n",
    );
    let _ = writeln!(
        plist,
        "  <key>StandardErrorPath</key>\n  <string>{}</string>\n</dict>\n</plist>",
        xml_escape(utf8(log)?)
    );
    Ok(plist)
}

fn xml_escape(value: &str) -> String {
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

fn utf8(path: &Path) -> anyhow::Result<&str> {
    path.to_str().with_context(|| {
        format!(
            "{} is not UTF-8, which a service file cannot hold",
            path.display()
        )
    })
}

#[cfg(test)]
#[path = "setup_service_tests.rs"]
mod tests;
