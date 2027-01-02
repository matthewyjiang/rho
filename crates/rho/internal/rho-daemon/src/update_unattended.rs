//! Updating rho with no person at a terminal: the daemon's update, for a
//! person's frontend (`rho/daemon/update`, `app::daemon_host::machine_update`).
//! It decides as `rho update` does ([`prepare`]) and says what it does to a
//! [`Report`] rather than a terminal. It never runs what may wait for a
//! person, such as `sudo`, a global Scoop install's elevation, or another
//! package manager than Scoop on Windows, naming the command instead, and
//! it trusts the rho it installed only once that rho printed its version.
//! Unlike `rho update`, it updates a user's Scoop install on Windows: the
//! daemon runs from its own copy of rho, so no process of its own keeps
//! Scoop from replacing rho. [`check_unattended`] is `rho update --check` the
//! same way, for `rho/daemon/update/check`.

use rho_daemon_link::{scoop::ScoopInstallScope, version::version_is_newer};
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{Output, Stdio},
    sync::{Mutex, PoisonError},
    time::Duration,
};

use anyhow::Context;
use rho_protocol::ClientEnvironment;
use rho_sessions::config::Releases;

use super::{
    announce, cargo_update_root_in, detect_install_method_in, finish_switch, latest_release,
    mise_tool_in, prepare, release_tag_to_version, scoop, update_in_place, By, InstallMethod,
    Lookups, Plan, Report, ScoopFolder, Switched, Target, UpdateCheck, Updater,
};
use crate::{
    daemon_install::Installed,
    installation::{installed_scoop_scope, scoop_root, Probe},
};
use rho_daemon_link::daemon::probe_version;
use rho_daemon_link::daemon::DaemonPaths;
use rho_other_agents::{client_variables, executable::started_path};

/// How long the installer may run.
//
// Tripwire: the slowest installer is `cargo install`, which builds rho from
// source: `cargo install rho-coding-agent --locked -j 8` of 3.10.0 took
// 562 s on a 24-core Linux machine (2026-12-03). An hour is 6.4 times that,
// room for a machine with a third of the cores, and still frees an update
// the installer hung, as one waiting on a lock or a stalled download would.
// The daemon's whole update of a Scoop install, `scoop update` and then
// `scoop update rho` downloading a 31 MB release, took 44 s and 61 s on
// GitHub's Windows runner (2026-12-08), far inside it.
const INSTALLER_DEADLINE: Duration = Duration::from_secs(60 * 60);

/// How long the installer's output is still read once it exited.
//
// Tripwire: what it wrote before exiting is already in the pipes, at most
// their capacity (64 KiB each by default on Linux, pipe(7)), which a read
// takes in far less; only a process it left running can keep a pipe open,
// and the update does not wait for that past 1 s.
const PIPE_DRAIN_AFTER_EXIT: Duration = Duration::from_secs(1);

/// The most bytes one line of the installer's output holds; a longer one,
/// as a progress meter that only ever writes `\r`, is split.
//
// The longest line of `scripts/install.sh`'s source is 153 bytes, and of
// that `cargo install` build's whole output 116 (measured with awk); the
// messages install.sh echoes, with a tag and an asset name in, stay near
// that. 4 KiB is 26 times it, and as much as a host stream's failure
// message carries.
const LINE_MAX_BYTES: usize = 4 * 1024;

/// How long each tool the update asks how rho was installed may take to
/// answer, in the login environment: `cargo install --list`, `mise ls`,
/// `pacman -Qqo`, `rpm -qf`, and `mise which rho` after the install.
//
// As the version probe's 10 s (`daemon::executable`, `PROBE_TIMEOUT`):
// short-lived processes of the same kind. `mise which` answered in 0.00 to
// 0.01 s, 5 runs, mise 2026.10.0 on Linux (2026-12-03); `mise ls
// --installed --json` in 0.00 to 0.01 s and `cargo install --list` in
// 0.01 s, 3 runs each, the same day. 10 s is 1000 times the slowest.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);

/// What an unattended update did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unattended {
    /// rho runs the latest release already.
    UpToDate,
    /// Only a person at a terminal can install `latest`, by running
    /// `command`: nothing ran.
    NeedsTerminal { latest: String, command: String },
    /// `method` installed rho `to`, as the installed rho printed it, where
    /// `lands` says.
    Installed {
        to: String,
        method: InstallMethod,
        lands: Lands,
    },
}

/// Where an update put the new rho, which decides how the daemon moves onto
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Lands {
    /// At the path the daemon runs from, so the daemon re-executes it.
    AtItsPath,
    /// At another path, this one, as mise and Scoop keep each version, so
    /// the daemon stops and the next client starts the new rho.
    AtAnotherPath(PathBuf),
}

/// Updates the rho this process runs, version `current_version`, as `rho
/// update` would, saying what it does and what the installer prints to
/// `report`. The installer runs in `environment` alone, with nothing on its
/// stdin. A method that needs a person answers
/// [`Unattended::NeedsTerminal`] without running anything. `replaced` is
/// the version a rho that already replaced this one at its path printed,
/// which the daemon waits to restart onto: when it is newer, nothing is
/// installed again. `switch` names the releases a person switches this
/// machine to.
///
/// # Errors
///
/// The lookup, the installer, or the installed rho failed, which the error
/// says; the rho that ran is left as the installer left it.
pub(crate) async fn update_unattended(
    current_version: &str,
    switch: Option<Releases>,
    replaced: Option<String>,
    environment: &ClientEnvironment,
    report: &mut impl Report,
) -> anyhow::Result<Unattended> {
    // Read before the installer replaces the file, after which Linux may
    // name the one this process runs `… (deleted)`.
    let own_path = started_path();
    let (method, lookups) = install_method(environment).await?;
    if let Some(releases) = switch {
        let target = Target::start_switch(releases, method)?;
        // It switches the rho installed, which the daemon may not run yet.
        let installed = replaced.as_deref().unwrap_or(current_version);
        let mut done = install(
            (installed, target),
            (method, &lookups),
            own_path,
            environment,
            report,
        )
        .await?;
        let switched = match &done {
            Unattended::NeedsTerminal { .. } => Switched::ByHand,
            Unattended::Installed { .. } => Switched::Installed,
            Unattended::UpToDate => Switched::NothingNewer,
        };
        report.say(finish_switch(releases, switched, installed)?);
        if let (Unattended::UpToDate, Some(to)) = (&done, replaced) {
            done = Unattended::Installed {
                to,
                method,
                lands: Lands::AtItsPath,
            };
        }
        return Ok(done);
    }
    // The upgrade watch probed it with `--version` already.
    if let Some(to) = replaced.filter(|to| version_is_newer(to, current_version)) {
        report.say(&format!(
            "rho v{to} already replaced this rho; the daemon moves onto it"
        ));
        return Ok(Unattended::Installed {
            to,
            method,
            lands: Lands::AtItsPath,
        });
    }
    let target = Target::followed(method);
    install(
        (current_version, target),
        (method, &lookups),
        own_path,
        environment,
        report,
    )
    .await
}

/// Installs the newest release of `target`'s over rho `current_version`,
/// which `method` installed as `lookups` found, as [`update_unattended`]
/// says.
async fn install(
    (current_version, target): (&str, Target),
    (method, lookups): (InstallMethod, &Lookups),
    own_path: io::Result<PathBuf>,
    environment: &ClientEnvironment,
    report: &mut impl Report,
) -> anyhow::Result<Unattended> {
    let (by, blocked) = daemon_update(method, lookups);
    if method.needs_terminal(by) {
        if let Some(why) = &blocked {
            tracing::info!(target: "rho_coding_agent::update::unattended", %why, "the update of a Scoop install needs a terminal");
            report.say(why);
        } else if let Updater::PrintsCommand(why) = method.updater(by) {
            report.say(why.why());
        }
        // As `rho/daemon/update/check` reports it, so both name one command.
        let update = latest_release(current_version, target)
            .await
            .context("could not check the latest rho release")?;
        let check = UpdateCheck::new(update, method, by, lookups)?;
        return Ok(match check.command {
            None => Unattended::UpToDate,
            Some(command) => Unattended::NeedsTerminal {
                latest: check.latest,
                command,
            },
        });
    }
    let Some(plan) = prepare(method, by, target, current_version, report).await? else {
        return Ok(Unattended::UpToDate);
    };
    announce(method, &plan, lookups, report)?;
    // A switch is to this release and no other.
    let mut exactly = None;
    match plan {
        Plan::Run { git_ref } => {
            run_command(method, &git_ref, lookups, environment, report).await?;
            if matches!(target, Target::Switch(_)) && method.has_beta() {
                exactly = release_tag_to_version(&git_ref);
            }
        }
        Plan::InPlace(update) => {
            update_in_place(method, &update, report).await?;
            exactly = Some(update.latest_version);
        }
        // Every method whose plan prints its command needs a terminal.
        Plan::Print { .. } => {
            anyhow::bail!("rho only prints the {} update command here", method.label())
        }
    }
    let (to, lands) = installed_version(method, own_path, environment, lookups, |path, version| {
        expected(path, version, current_version, exactly.as_deref())
    })
    .await?;
    target.finish_update(current_version, &to, report);
    Ok(Unattended::Installed { to, method, lands })
}

/// What `rho update --check` reports for the rho this process runs,
/// version `current_version`, or for a switch of it to the releases
/// `switch` names, with how rho was installed found as
/// [`update_unattended`] finds it, in the login `environment`. A switch is
/// of the rho installed, so of the one that already `replaced` this one.
///
/// # Errors
///
/// The release or install-method lookup failed, or the update command
/// could not be resolved, which the error says.
pub(crate) async fn check_unattended(
    current_version: &str,
    switch: Option<Releases>,
    replaced: Option<String>,
    environment: &ClientEnvironment,
) -> anyhow::Result<UpdateCheck> {
    let (method, lookups) = install_method(environment).await?;
    let installed = replaced.as_deref().filter(|_| switch.is_some());
    let current_version = installed.unwrap_or(current_version);
    let update = latest_release(current_version, Target::checked(switch, method)).await?;
    let (by, _) = daemon_update(method, &lookups);
    UpdateCheck::new(update, method, by, &lookups)
}

/// The daemon's update of rho installed by `method`, with Scoop's folder
/// as it is now in the Scoop root `lookups` found, and why it is blocked,
/// naming what holds it. Only a user's Scoop install is looked at; the
/// daemon runs no other install's Scoop.
fn daemon_update(method: InstallMethod, lookups: &Lookups) -> (By, Option<String>) {
    if method != InstallMethod::Scoop {
        return (By::Daemon(ScoopFolder::Free), None);
    }
    let folder = lookups
        .scoop_root(ScoopInstallScope::User)
        .map_err(|error| format!("{error:#}"))
        .and_then(|root| scoop::folder(&root));
    match folder {
        Ok(()) => (By::Daemon(ScoopFolder::Free), None),
        Err(why) => (By::Daemon(ScoopFolder::Blocked), Some(why)),
    }
}

/// How the rho this process runs was installed, and what its update command
/// names, as the user's login `environment` finds them: the daemon's own
/// may lack the `PATH` that finds `cargo` and `mise`, as one started over a
/// non-interactive ssh does, and then takes a Cargo install for the
/// install script's. A daemon running from its own copy, as for a Scoop
/// install, is told by where Scoop has rho, not by the copy's path, which
/// detection would take for the install script's and update the copy.
/// Scoop's roots are the login's too: on Windows the daemon's own
/// environment, which keeps `SCOOP` and `SCOOP_GLOBAL` from the client
/// that started it (`daemon::platform::MACHINE_VARIABLES`).
///
/// Each update looks afresh, so a lookup that failed is not kept. The
/// lookups run tools, so they run off the async runtime, each for at most
/// [`LOOKUP_TIMEOUT`]; one that ran past it fails the update rather than
/// leaving it to guess.
async fn install_method(
    environment: &ClientEnvironment,
) -> anyhow::Result<(InstallMethod, Lookups)> {
    let copies = DaemonPaths::of_this_process().map(|paths| paths.copies_dir());
    let copied = match (super::current_exe(), copies) {
        (Ok(executable), Ok(copies)) => is_copy(&executable, &copies),
        _ => false,
    };
    let login = Login::new(
        environment.clone(),
        tokio::runtime::Handle::current(),
        LOOKUP_TIMEOUT,
    );
    tokio::task::spawn_blocking(move || {
        let method = if copied {
            match installed_scoop_scope(&login) {
                ScoopInstallScope::User => InstallMethod::Scoop,
                ScoopInstallScope::Global => InstallMethod::ScoopGlobal,
            }
        } else {
            detect_install_method_in(&login)
        };
        let cargo_root = match method {
            InstallMethod::Cargo => cargo_update_root_in(&login),
            _ => None,
        };
        let scoop_root = method
            .scoop_scope()
            .and_then(|scope| scoop_root(scope, &login));
        if let Some(why) = login.timed_out() {
            anyhow::bail!("{why}");
        }
        // Only a command names it, so a check with no update, as `rho
        // update --check` does, never needs it found.
        let mise_tool = match method {
            InstallMethod::Mise => mise_tool_in(&login).map_err(|err| format!("{err:#}")),
            _ => Err("rho was not installed with mise".to_owned()),
        };
        Ok((
            method,
            Lookups::Found {
                cargo_root,
                mise_tool,
                scoop_root,
            },
        ))
    })
    .await
    .context("could not tell how rho was installed")?
    .context("could not tell how rho was installed")
}

/// The user's login, as the daemon's update asks it how rho was installed:
/// its `environment` alone, each tool run from its home for at most
/// `timeout`, [`LOOKUP_TIMEOUT`]. It blocks on `runtime` while a tool runs,
/// so it is asked off the runtime ([`tokio::task::spawn_blocking`]). It
/// keeps the first lookup that ran past its time, which then fails the
/// detection, where the tool's answer alone would read as "not installed
/// that way".
struct Login {
    environment: ClientEnvironment,
    runtime: tokio::runtime::Handle,
    timeout: Duration,
    timed_out: Mutex<Option<String>>,
}

impl Login {
    fn new(
        environment: ClientEnvironment,
        runtime: tokio::runtime::Handle,
        timeout: Duration,
    ) -> Self {
        Self {
            environment,
            runtime,
            timeout,
            timed_out: Mutex::default(),
        }
    }

    /// Why the first lookup that ran past its time failed.
    fn timed_out(&self) -> Option<String> {
        self.timed_out
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Probe for Login {
    fn var(&self, name: &str) -> Option<OsString> {
        client_variables::find(self.environment.iter(), name).map(OsString::from)
    }

    fn output(&self, command: std::process::Command) -> io::Result<Output> {
        let shown = std::iter::once(command.get_program())
            .chain(command.get_args())
            .map(|part| part.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        let mut command = tokio::process::Command::from(command);
        command
            .env_clear()
            .envs(self.environment.iter())
            .stdin(Stdio::null())
            .kill_on_drop(true);
        if let Some(home) = self.var("HOME") {
            command.current_dir(home);
        }
        let ran = self
            .runtime
            .block_on(async { tokio::time::timeout(self.timeout, command.output()).await });
        ran.unwrap_or_else(|_| {
            let why = format!(
                "`{shown}` did not answer within LOOKUP_TIMEOUT ({:?})",
                self.timeout
            );
            let mut kept = self
                .timed_out
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if kept.is_none() {
                *kept = Some(why.clone());
            }
            Err(io::Error::new(io::ErrorKind::TimedOut, why))
        })
    }
}

/// The rho Scoop runs, when `executable` is a copy a daemon or a bridge of
/// a Scoop install runs ([`is_copy`]), which no update replaces; `None`
/// for any other executable. Fails when Scoop's folder, or its rho, is not
/// where this process looks.
pub(crate) fn scoop_rho_of_copy(executable: &Path) -> anyhow::Result<Option<PathBuf>> {
    let paths = DaemonPaths::of_this_process()?;
    if ![paths.copies_dir(), paths.bridge_copies_dir()]
        .iter()
        .any(|copies| is_copy(executable, copies))
    {
        return Ok(None);
    }
    let probe = crate::installation::ThisProcess;
    scoop_root(installed_scoop_scope(&probe), &probe)
        .map(|root| scoop::current_rho(&root))
        .filter(|rho| rho.exists())
        .map(Some)
        .with_context(|| {
            format!(
                "{} is a copy of a Scoop install's rho, and Scoop's own rho could not be found; run rho from a terminal instead",
                executable.display()
            )
        })
}

/// Whether `executable` is one of the copies in `copies`, the directory
/// a daemon or a bridge runs copies of rho from (`daemon::RunFrom::Copy`).
pub(crate) fn is_copy(executable: &Path, copies: &Path) -> bool {
    let dir = |path: &Path| std::fs::canonicalize(path).ok();
    let copies = dir(copies);
    copies.is_some() && executable.parent().and_then(dir) == copies
}

/// The version the rho `method` installed prints, and where it is: at
/// `own_path`, the path this process runs from, or, for mise and Scoop,
/// which keep each version at a path of its own, where mise says, or in the
/// Scoop root `lookups` found. `check` says whether it is the one the
/// update was to install.
async fn installed_version(
    method: InstallMethod,
    own_path: io::Result<PathBuf>,
    environment: &ClientEnvironment,
    lookups: &Lookups,
    check: impl FnOnce(&Path, String) -> anyhow::Result<String>,
) -> anyhow::Result<(String, Lands)> {
    let (path, lands) = match method.installs() {
        Installed::OverTheExecutable | Installed::MovingTheRunningAside => (
            own_path.context("could not find the rho the daemon runs")?,
            Lands::AtItsPath,
        ),
        Installed::AtAnotherPath => {
            let path = match method.scoop_scope() {
                Some(scope) => scoop::current_rho(&lookups.scoop_root(scope)?),
                // mise, the one other method that installs at another path.
                None => mise_which(environment).await?,
            };
            (path.clone(), Lands::AtAnotherPath(path))
        }
    };
    let version = probe_version(&path).await.with_context(|| {
        format!(
            "the installer finished, but {} does not run as rho",
            path.display()
        )
    })?;
    let version = check(&path, version).map_err(|unchanged| {
        match method.scoop_scope() {
            // Scoop exits successfully when it skips an app, having
            // printed why.
            Some(_) => anyhow::anyhow!(
                "{unchanged}: Scoop installed nothing newer, and its output above says why, such as a program that started running from its folder meanwhile, or a bucket without the release yet"
            ),
            None => unchanged,
        }
    })?;
    Ok((version, lands))
}

/// `version`, which the rho at `path` printed, unless it is not the one the
/// update was `exactly` to install, or, where it names none, no newer than
/// `current_version`: then the installer changed nothing the daemon runs.
fn expected(
    path: &Path,
    version: String,
    current_version: &str,
    exactly: Option<&str>,
) -> anyhow::Result<String> {
    let installed = match exactly {
        Some(exactly) => version == exactly,
        None => version_is_newer(&version, current_version),
    };
    if !installed {
        anyhow::bail!(
            "the installer finished, but {} still reports rho {version}",
            path.display()
        );
    }
    Ok(version)
}

/// The `rho` that mise runs for the user, as `mise which rho` names it in
/// the login `environment`, from the home, so no project's mise config
/// picks another version.
async fn mise_which(environment: &ClientEnvironment) -> anyhow::Result<PathBuf> {
    let mut command = tokio::process::Command::new("mise");
    command
        .args(["which", "rho"])
        .env_clear()
        .envs(environment.iter())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(home) = client_variables::find(environment.iter(), "HOME") {
        command.current_dir(home);
    }
    let output = tokio::time::timeout(LOOKUP_TIMEOUT, command.output())
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "`mise which rho` did not answer within LOOKUP_TIMEOUT ({} s)",
                LOOKUP_TIMEOUT.as_secs()
            )
        })?
        .context("could not run `mise which rho`")?;
    let printed = String::from_utf8_lossy(&output.stdout);
    let path = PathBuf::from(printed.trim());
    if !output.status.success() || !path.is_absolute() {
        anyhow::bail!(
            "`mise which rho` named no rho ({}); the installer finished all the same",
            output.status
        );
    }
    Ok(path)
}

/// Runs Scoop's two steps for a user's Scoop install, `scoop update`, which
/// refreshes Scoop and its buckets so the release's manifest is seen, then
/// `scoop update rho`, as the command rho prints for it, saying each line
/// they print to `report`. On Windows the daemon's update runs no other
/// method's command (`InstallMethod::updater`).
#[cfg(windows)]
async fn run_command(
    method: InstallMethod,
    _git_ref: &str,
    lookups: &Lookups,
    environment: &ClientEnvironment,
    report: &mut impl Report,
) -> anyhow::Result<()> {
    if method != InstallMethod::Scoop {
        anyhow::bail!("rho runs no {} update command on Windows", method.label());
    }
    // `scoop::folder` found the script there, in `daemon_update`.
    let script = scoop::script(&lookups.scoop_root(ScoopInstallScope::User)?);
    // Unlike the printed `scoop update; scoop update rho`, a failed refresh
    // stops here: `scoop update rho` would then find no newer manifest, and
    // the refresh's own failure says why far better than that would.
    for step in scoop::steps(ScoopInstallScope::User) {
        let mut command = tokio::process::Command::new("powershell.exe");
        command
            .args(scoop::powershell_args(&script, step))
            .env_clear()
            .envs(environment.iter())
            // Windows PowerShell finds its own modules without it. One that
            // PowerShell 7 set, as for a daemon started from `pwsh`, points
            // it at PowerShell 7's, where it finds no `Get-FileHash`, and
            // Scoop's hash check of every download fails.
            .env_remove("PSModulePath")
            // A console of its own, with no window: Ctrl+C in a console
            // the daemon was started from by hand never reaches Scoop.
            .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        let label = format!("`scoop {}`", step.join(" "));
        run_reporting(command, &label, INSTALLER_DEADLINE, report).await?;
    }
    Ok(())
}

/// Runs `method`'s update command, pinned to `git_ref` and naming what
/// `lookups` found, in `environment`, saying each line it prints to
/// `report`.
#[cfg(not(windows))]
async fn run_command(
    method: InstallMethod,
    git_ref: &str,
    lookups: &Lookups,
    environment: &ClientEnvironment,
    report: &mut impl Report,
) -> anyhow::Result<()> {
    let command = super::update_command(method, git_ref, lookups, Some(environment))?;
    let label = format!("{} update command", method.label());
    run_reporting(command, &label, INSTALLER_DEADLINE, report).await
}

/// Runs `command`, `label`, with nothing on its stdin, saying each line it
/// prints, to stdout or stderr, to `report` as it prints it. Fails as `rho
/// update` does when it exits unsuccessfully, and once it ran past
/// `deadline`, when it is killed: on Unix with what it started, its process
/// group; on Windows the installer alone, PowerShell for Scoop, as Windows
/// has no group to kill short of a job, which would kill it with the daemon
/// too.
///
/// The update ends once the installer exited, with what it printed until
/// then and for [`PIPE_DRAIN_AFTER_EXIT`] after, so a process it left
/// running cannot hold the update up by keeping its output open. Nothing
/// kills the installer when the update is dropped, as when the daemon
/// stops: its output is read to its end all the same, while the daemon
/// runs, so it never writes to a closed pipe before then.
async fn run_reporting(
    mut command: tokio::process::Command,
    label: &str,
    deadline: Duration,
    report: &mut impl Report,
) -> anyhow::Result<()> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Its own group, so a deadline stops what it started too.
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .spawn()
        .with_context(|| format!("failed to run {label}"))?;
    let (sender, mut lines) = tokio::sync::mpsc::unbounded_channel();
    if let Some(stdout) = child.stdout.take() {
        tokio::spawn(forward_lines(stdout, sender.clone()));
    }
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(forward_lines(stderr, sender));
    }
    let status = {
        let mut deadline_passed = std::pin::pin!(tokio::time::sleep(deadline));
        let mut open = true;
        loop {
            tokio::select! {
                // Cancel-safe, so asked again on each turn.
                status = child.wait() => break status,
                line = lines.recv(), if open => match line {
                    Some(line) => report.say(&line),
                    None => open = false,
                },
                () = &mut deadline_passed => {
                    kill_installer(&mut child);
                    anyhow::bail!(
                        "{label} ran past INSTALLER_DEADLINE ({} min), so rho stopped it",
                        deadline.as_secs() / 60
                    );
                }
            }
        }
    }
    .with_context(|| format!("failed to run {label}"))?;
    let drained = async {
        while let Some(line) = lines.recv().await {
            report.say(&line);
        }
    };
    let _ = tokio::time::timeout(PIPE_DRAIN_AFTER_EXIT, drained).await;
    if !status.success() {
        anyhow::bail!("{label} exited with {status}");
    }
    Ok(())
}

/// Kills the installer `child` and the process group it leads.
#[cfg(unix)]
fn kill_installer(child: &mut tokio::process::Child) {
    if let Some(group) = child
        .id()
        .and_then(|group| libc::pid_t::try_from(group).ok())
    {
        // SAFETY: killpg takes no pointers; the group is the installer's,
        // which it led.
        unsafe { libc::killpg(group, libc::SIGKILL) };
    }
}

/// Kills the installer `child`.
#[cfg(windows)]
fn kill_installer(child: &mut tokio::process::Child) {
    // One that exited meanwhile has nothing left to kill.
    let _ = child.start_kill();
}

/// Sends each line of `output` to `lines`, without its line ending and at
/// most [`LINE_MAX_BYTES`] long, until it closes. Bytes that are not UTF-8,
/// as a character a long line is split in, read as U+FFFD. Once nobody
/// listens, it reads on to the end all the same.
async fn forward_lines(
    output: impl tokio::io::AsyncRead + Unpin,
    lines: tokio::sync::mpsc::UnboundedSender<String>,
) {
    use tokio::io::AsyncBufReadExt as _;

    let mut output = tokio::io::BufReader::new(output);
    let mut line = Vec::new();
    let send = |line: &mut Vec<u8>| {
        let text = String::from_utf8_lossy(line);
        // Fails once nobody listens; the output is read on regardless.
        let _ = lines.send(text.trim_end_matches(['\n', '\r']).to_owned());
        line.clear();
    };
    loop {
        let chunk = match output.fill_buf().await {
            Ok([]) | Err(_) => break,
            Ok(chunk) => chunk,
        };
        let room = &chunk[..chunk.len().min(LINE_MAX_BYTES - line.len())];
        let (taken, ended) = match room.iter().position(|byte| *byte == b'\n') {
            Some(end) => (end + 1, true),
            None => (room.len(), line.len() + room.len() == LINE_MAX_BYTES),
        };
        line.extend_from_slice(&room[..taken]);
        output.consume(taken);
        if ended {
            send(&mut line);
        }
    }
    if !line.is_empty() {
        send(&mut line);
    }
}

#[cfg(test)]
#[path = "update_unattended_tests.rs"]
mod tests;
