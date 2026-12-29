#[cfg(not(windows))]
use std::process::Stdio;
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

use crate::daemon_install::{self, Installed};
use crate::installation::{
    self, cargo_install_root_contains_crate, cargo_update_root_for_exe, InstallHint,
    ManagedInstallation, Probe, ScoopInstallScope, ThisProcess,
};
use anyhow::Context;
#[cfg(not(windows))]
use rho_protocol::ClientEnvironment;
use serde::Serialize;
#[cfg(not(windows))]
use tokio::process::Command;

#[path = "update_check.rs"]
mod check;
#[path = "update_in_place.rs"]
mod in_place;
#[path = "update_lookup.rs"]
mod lookup;
#[path = "update_scoop.rs"]
mod scoop;
pub(crate) use scoop::ScoopFolder;
#[path = "update_unattended.rs"]
mod unattended;
pub(crate) use check::{run_check, CheckFormat, UpdateCheck};
#[cfg(windows)]
pub(crate) use in_place::remove_update_leftovers;
pub(crate) use in_place::{hold_swaps, process_runs, verify_checksum};
pub(crate) use lookup::{latest_release_tag, redirected_tag, LookupError};
pub(crate) use unattended::{
    check_unattended, is_copy, scoop_rho_of_copy, update_unattended, Lands, Unattended,
};

const CRATE_NAME: &str = "rho-coding-agent";
const RELEASE_TAG_PREFIX: &str = "rho-coding-agent-v";
const PACMAN_PACKAGE_TARGET: &str = "mjiang-extras/rho-coding-agent";
const DNF_PACKAGE: &str = "rho-coding-agent";
const SCOOP_PACKAGE: &str = "rho";
const REPOSITORY: &str = "https://github.com/matthewyjiang/rho";
/// The mise tool of a rho that mise installed from crates.io.
const MISE_CRATES_IO_TOOL: &str = "cargo:rho-coding-agent";
/// Shell command that fetches and runs `install.sh` from `git_ref`. Pinned to
/// the release tag being installed so an update runs reviewed, released code
/// rather than whatever `main` holds at that moment.
#[cfg(not(windows))]
fn script_install_sh_command(git_ref: &str) -> String {
    format!(
        "tmp=$(mktemp) || exit; curl --proto '=https' --tlsv1.2 -LsSf \
         https://raw.githubusercontent.com/matthewyjiang/rho/{git_ref}/scripts/install.sh \
         -o \"$tmp\"; status=$?; if [ $status -eq 0 ]; then sh \"$tmp\"; status=$?; fi; \
         rm -f \"$tmp\"; exit $status"
    )
}

/// PowerShell equivalent of [`script_install_sh_command`], pinned to `git_ref`.
#[cfg(windows)]
fn script_install_ps1_command(git_ref: &str) -> String {
    format!(
        "irm https://raw.githubusercontent.com/matthewyjiang/rho/{git_ref}/scripts/install.ps1 | iex"
    )
}

/// Accepts a release tag for interpolation into the installer shell command only
/// when it is a plain git ref. An unexpected tag (metacharacters, spaces) would
/// otherwise inject into `sh -c`, so fall back to `main` rather than run it.
fn install_script_ref(tag: String) -> String {
    let is_plain_ref = !tag.is_empty()
        && tag
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'/'));
    if is_plain_ref {
        tag
    } else {
        "main".to_string()
    }
}

/// The newest published rho release, next to the running version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub latest_tag: String,
    pub latest_version: String,
    pub current_version: String,
}

impl UpdateInfo {
    /// Whether the latest release is newer than the running rho.
    pub fn is_available(&self) -> bool {
        version_is_newer(&self.latest_version, &self.current_version)
    }
}

/// How rho was installed, which decides how `rho update` updates it. The
/// serialized names are the ones `rho update --check --json` reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstallMethod {
    Cargo,
    Mise,
    Pacman,
    Dnf,
    Scoop,
    ScoopGlobal,
    Script,
}

impl InstallMethod {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cargo => "Cargo",
            Self::Mise => "mise",
            Self::Pacman => "pacman",
            Self::Dnf => "dnf",
            Self::Scoop => "Scoop",
            Self::ScoopGlobal => "Scoop (global)",
            Self::Script => "install script",
        }
    }

    /// The Scoop scope of a Scoop install.
    pub(crate) fn scoop_scope(self) -> Option<ScoopInstallScope> {
        match self {
            Self::Scoop => Some(ScoopInstallScope::User),
            Self::ScoopGlobal => Some(ScoopInstallScope::Global),
            Self::Cargo | Self::Mise | Self::Pacman | Self::Dnf | Self::Script => None,
        }
    }

    /// How `by` installs a release for this method on this platform.
    fn updater(self, by: By) -> Updater {
        if self.leaves_cargo() {
            return Updater::PrintsCommand(Printed::LeavesCargo);
        }
        if !cfg!(windows) {
            return Updater::Command;
        }
        match self {
            Self::Script => Updater::InPlace,
            // Scoop is PowerShell, so this starts a hidden `powershell.exe`,
            // which rho#106 otherwise avoids: what got rho flagged there was
            // an `irm | iex` download run as a command string. This runs
            // Scoop's local `scoop.ps1` with `-File`, as Scoop's own
            // `scoop.cmd` shim does each time a person types `scoop`.
            Self::Scoop => match by {
                By::Daemon(ScoopFolder::Free) => Updater::Command,
                By::Daemon(ScoopFolder::Blocked) | By::RhoUpdate => {
                    Updater::PrintsCommand(Printed::ScoopSkipsRunningRho)
                }
            },
            Self::ScoopGlobal => Updater::PrintsCommand(Printed::ScoopGlobalNeedsAdmin),
            Self::Cargo | Self::Mise | Self::Pacman | Self::Dnf => {
                Updater::PrintsCommand(Printed::NoShellOnWindows)
            }
        }
    }

    /// Whether this is a Cargo install on a machine the installer has a rho
    /// for. crates.io gets no new versions of rho (the last is 3.38), so its
    /// update is a switch to the installer. Elsewhere, as on an Intel Mac,
    /// Cargo builds the release from its tag.
    fn leaves_cargo(self) -> bool {
        self == Self::Cargo && lookup::ARCHIVE.is_some()
    }

    /// Where this method's update puts the new rho, which decides whether
    /// a running daemon can re-execute it in place. Who runs the update
    /// does not change it.
    fn installs(self) -> Installed {
        match self {
            Self::Script if cfg!(windows) => Installed::MovingTheRunningAside,
            Self::Cargo if self.leaves_cargo() => Installed::AtAnotherPath,
            Self::Cargo | Self::Pacman | Self::Dnf | Self::Script => Installed::OverTheExecutable,
            Self::Mise | Self::Scoop | Self::ScoopGlobal => Installed::AtAnotherPath,
        }
    }

    /// Whether the update `by` runs needs a person at a terminal to finish:
    /// pacman and dnf ask for sudo's password, and where rho only prints
    /// the command, a person runs it.
    fn needs_terminal(self, by: By) -> bool {
        match self.updater(by) {
            Updater::PrintsCommand(_) => true,
            Updater::InPlace => false,
            Updater::Command => match self {
                Self::Pacman | Self::Dnf => true,
                Self::Cargo | Self::Mise | Self::Scoop | Self::ScoopGlobal | Self::Script => false,
            },
        }
    }

    /// The command shown to the user. Fails when a mise install's tool cannot
    /// be resolved, rather than showing a command that would not work.
    pub fn update_command(self, git_ref: &str) -> anyhow::Result<String> {
        self.update_command_in(git_ref, &Lookups::OfThisProcess)
    }

    /// [`Self::update_command`], naming what `lookups` found.
    fn update_command_in(self, git_ref: &str, lookups: &Lookups) -> anyhow::Result<String> {
        Ok(match self {
            Self::Cargo if self.leaves_cargo() => leave_cargo_command_display(
                lookups.cargo_root().as_deref(),
                rho_is_where_the_installer_writes(),
            ),
            Self::Cargo => cargo_build_command_display(git_ref, lookups.cargo_root().as_deref()),
            Self::Mise => mise_update_command_display(lookups.mise_tool()?),
            Self::Pacman => pacman_update_command_display(),
            Self::Dnf => dnf_update_command_display(),
            Self::Scoop => scoop::command_display(ScoopInstallScope::User),
            Self::ScoopGlobal => scoop::command_display(ScoopInstallScope::Global),
            Self::Script => script_update_command_display(git_ref),
        })
    }
}

/// Who runs an update, which decides how it can install a release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    /// `rho update`, from the installed rho, in a person's terminal: for a
    /// Scoop install, a process in Scoop's folder.
    RhoUpdate,
    /// The daemon's update for a person's frontend ([`update_unattended`]),
    /// with Scoop's folder as the daemon found it. For a Scoop install the
    /// daemon runs from its own copy of rho (`daemon::RunFrom::Copy`).
    Daemon(ScoopFolder),
}

/// How an update installs a release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Updater {
    /// Runs the install method's update command.
    Command,
    /// Downloads the release and replaces its own executable
    /// (`update_in_place.rs`): the install script's rho on Windows, where
    /// running the script meant a hidden PowerShell (rho#106).
    InPlace,
    /// Prints the install method's command for a person to run, for the
    /// reason it holds.
    PrintsCommand(Printed),
}

/// Why an update prints the install method's command rather than run it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Printed {
    /// The command replaces Cargo's rho with the installer's
    /// ([`InstallMethod::leaves_cargo`]), which is for a person to decide.
    LeavesCargo,
    /// rho starts no package manager's shell on Windows (rho#106), where
    /// only a Scoop install updates unattended.
    NoShellOnWindows,
    /// Scoop skips an app while any process runs from its folder
    /// (`test_running_process` in Scoop's `lib/install.ps1`), as the rho
    /// running `rho update` does.
    ScoopSkipsRunningRho,
    /// Scoop updates a global app only for an administrator (`scoop
    /// update -g` refuses otherwise, in Scoop's `libexec/scoop-update.ps1`),
    /// and nothing unattended can say yes to elevating.
    ScoopGlobalNeedsAdmin,
}

impl Printed {
    /// The reason, as `rho update` says it before the command.
    fn why(self) -> &'static str {
        match self {
            Self::LeavesCargo if cfg!(windows) => {
                "new versions of rho no longer come through crates.io, so Cargo can't update it. This PowerShell command switches to rho's installer and then removes Cargo's rho; your settings, logins and sessions stay."
            }
            Self::LeavesCargo => {
                "new versions of rho no longer come through crates.io, so Cargo can't update it. This command switches to rho's installer and then removes Cargo's rho; your settings, logins and sessions stay. A running daemon stays on the old rho until you run `rho daemon restart`, which interrupts work in progress; if you turned on `rho daemon service`, run `rho daemon service on` first."
            }
            Self::NoShellOnWindows => {
                "automatic updates are disabled on Windows to avoid launching background shells that can trigger security software."
            }
            Self::ScoopSkipsRunningRho => {
                "Scoop skips rho while a rho runs from Scoop's folder, as this one does, so run the command once it exits."
            }
            Self::ScoopGlobalNeedsAdmin => {
                "Scoop updates a global install only for an administrator, so run the command in a terminal opened as one."
            }
        }
    }
}

/// Looks up the newest published release. `rho update`, `rho update --check`,
/// and the TUI's update notice all ask this.
pub async fn latest_release(current_version: &str) -> anyhow::Result<UpdateInfo> {
    let latest_tag = latest_release_tag().await?;
    let Some(latest_version) = release_tag_to_version(&latest_tag) else {
        anyhow::bail!("latest release tag '{latest_tag}' does not contain a version");
    };
    Ok(UpdateInfo {
        latest_tag,
        latest_version,
        current_version: current_version.to_string(),
    })
}

pub async fn update_notice(current_version: &str) -> Option<String> {
    match tokio::time::timeout(Duration::from_millis(900), latest_release(current_version)).await {
        Ok(Ok(update)) if update.is_available() => {
            let method = detect_install_method();
            Some(format!(
                "update available: v{} (current v{}). run `rho update` to {} via {}.",
                update.latest_version,
                update.current_version,
                update_action_label(method),
                method.label()
            ))
        }
        Ok(Ok(_)) | Ok(Err(_)) | Err(_) => None,
    }
}

/// Where an update says what it does, a line at a time: `rho update`
/// prints to its terminal ([`Terminal`]), and the daemon's update streams
/// to the client that asked (`app::daemon_host::machine_update`). Neither
/// may block: an update never waits on its report.
pub(crate) trait Report {
    /// A line `rho update` prints to stdout.
    fn say(&mut self, line: &str);
    /// A warning, which `rho update` prints to stderr.
    fn warn(&mut self, line: &str);
}

/// `rho update`'s report: its terminal.
struct Terminal;

impl Report for Terminal {
    fn say(&mut self, line: &str) {
        println!("{line}");
    }

    fn warn(&mut self, line: &str) {
        eprintln!("{line}");
    }
}

/// What an update command names besides how rho was installed: the Cargo
/// root that holds rho, for a Cargo install, the mise tool that installed
/// it, for a mise one, and the Scoop root that holds it, for a Scoop one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Lookups {
    /// Looked up in this process's environment as the command needs them,
    /// as `rho update` does.
    OfThisProcess,
    /// Looked up already, as the daemon's update does in the user's login
    /// environment (`unattended::install_method`).
    Found {
        cargo_root: Option<PathBuf>,
        /// The tool, or why it could not be found, which fails only a
        /// command that names it, as for [`Self::OfThisProcess`].
        mise_tool: Result<String, String>,
        /// The Scoop root of a Scoop install's scope, which holds rho and
        /// Scoop itself ([`installation::scoop_root`]).
        scoop_root: Option<PathBuf>,
    },
}

impl Lookups {
    /// The Cargo root to pass `cargo install --root`, unless rho is in
    /// Cargo's default one.
    fn cargo_root(&self) -> Option<PathBuf> {
        match self {
            Self::OfThisProcess => current_cargo_update_root(),
            Self::Found { cargo_root, .. } => cargo_root.clone(),
        }
    }

    /// The mise tool that installed rho. Fails for the one from crates.io,
    /// which gets no new versions, saying how to switch.
    fn mise_tool(&self) -> anyhow::Result<&str> {
        let tool = match self {
            Self::OfThisProcess => current_mise_tool()?,
            Self::Found { mise_tool, .. } => mise_tool.as_deref().map_err(|err| {
                anyhow::anyhow!("could not find the mise tool that installed rho: {err}")
            })?,
        };
        if tool == MISE_CRATES_IO_TOOL {
            let instead = if lookup::ARCHIVE.is_some() {
                format!("Switch to rho's GitHub releases: mise use -g 'github:matthewyjiang/rho[version_prefix=rho-coding-agent-v]' && mise unuse -g {tool}")
            } else {
                "Build it from source: https://matthewyjiang.github.io/rho/installation#build-from-source".to_owned()
            };
            anyhow::bail!(
                "new versions of rho no longer come through crates.io, so mise can't update {tool}. {instead}"
            );
        }
        Ok(tool)
    }

    /// The root of Scoop's `scope`, which holds a Scoop install's rho. A
    /// [`Self::Found`] one was looked up for the install's own scope.
    fn scoop_root(&self, scope: ScoopInstallScope) -> anyhow::Result<PathBuf> {
        let root = match self {
            Self::OfThisProcess => installation::scoop_root(scope, &ThisProcess),
            Self::Found { scoop_root, .. } => scoop_root.clone(),
        };
        root.context(
            "could not find Scoop's folder: set SCOOP, or SCOOP_GLOBAL for a global install",
        )
    }
}

/// What `rho update` does, once it looked up the latest release.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// Runs the install method's command, pinned to `git_ref`.
    Run { git_ref: String },
    /// Prints the install method's command, pinned to `git_ref`, for the
    /// reason `why` holds.
    Print { git_ref: String, why: Printed },
    /// Replaces the running rho with the release.
    InPlace(UpdateInfo),
}

impl Plan {
    /// `latest` is the release when one is newer, or why it could not be
    /// looked up. The in-place update and a build with Cargo fail without
    /// it: another command goes on, pinned to `main`, which `report` hears.
    fn new(
        method: InstallMethod,
        by: By,
        latest: anyhow::Result<UpdateInfo>,
        report: &mut impl Report,
    ) -> anyhow::Result<Self> {
        let mut git_ref = |latest: anyhow::Result<UpdateInfo>| match latest {
            Ok(update) => install_script_ref(update.latest_tag),
            Err(err) => {
                report.warn(&format!("warning: could not check latest release: {err}"));
                report.say(&format!(
                    "continuing with {} update command.",
                    method.label()
                ));
                "main".to_string()
            }
        };
        Ok(match method.updater(by) {
            // It builds a release's tag, and `main` is none.
            Updater::Command if method == InstallMethod::Cargo => Self::Run {
                git_ref: install_script_ref(
                    latest
                        .context("could not check the latest rho release")?
                        .latest_tag,
                ),
            },
            Updater::Command => Self::Run {
                git_ref: git_ref(latest),
            },
            Updater::PrintsCommand(why) => Self::Print {
                git_ref: git_ref(latest),
                why,
            },
            Updater::InPlace => {
                Self::InPlace(latest.context("could not check the latest rho release")?)
            }
        })
    }
}

/// Looks up the latest release for `method`, saying so to `report` as `rho
/// update` does, and plans the update `by` runs; `None` once rho is up to
/// date. Both `rho update` and the daemon's update ([`update_unattended`])
/// start here.
async fn prepare(
    method: InstallMethod,
    by: By,
    current_version: &str,
    report: &mut impl Report,
) -> anyhow::Result<Option<Plan>> {
    report.say(&format!("detected install method: {}", method.label()));

    let latest = match latest_release(current_version).await {
        Ok(update) if update.is_available() => {
            report.say(&format!(
                "rho v{} is available (current v{}).",
                update.latest_version, update.current_version
            ));
            Ok(update)
        }
        Ok(_) => {
            report.say(&format!("rho is up to date (v{current_version})."));
            return Ok(None);
        }
        Err(err) => Err(err),
    };
    Plan::new(method, by, latest, report).map(Some)
}

/// Says what `plan` runs, naming what `lookups` found, and what `method`
/// may ask of a person, as `rho update` does before it installs.
fn announce(
    method: InstallMethod,
    plan: &Plan,
    lookups: &Lookups,
    report: &mut impl Report,
) -> anyhow::Result<()> {
    match plan {
        Plan::Run { git_ref } | Plan::Print { git_ref, .. } => {
            report.say(&format!(
                "update command: {}",
                method.update_command_in(git_ref, lookups)?
            ));
        }
        Plan::InPlace(_) => {}
    }
    match method {
        InstallMethod::Pacman => report.say("pacman may prompt for your sudo password."),
        InstallMethod::Dnf => report.say("dnf may prompt for your sudo password."),
        InstallMethod::Mise => report.say(
            "mise upgrades within your configured version request; a pinned version stays pinned.",
        ),
        InstallMethod::Cargo
        | InstallMethod::Scoop
        | InstallMethod::ScoopGlobal
        | InstallMethod::Script => {}
    }
    Ok(())
}

pub async fn run_update(current_version: &str) -> anyhow::Result<()> {
    let method = detect_install_method();
    let mut terminal = Terminal;
    let Some(plan) = prepare(method, By::RhoUpdate, current_version, &mut terminal).await? else {
        return Ok(());
    };
    announce(method, &plan, &Lookups::OfThisProcess, &mut terminal)?;

    let mut output = std::io::stdout();
    // The daemon is a courtesy to the update, never a reason to fail it: one
    // that could not be asked is reported and the update goes on.
    let watched = daemon_install::before_update(method.installs(), &mut output)
        .await
        .inspect_err(|error| {
            eprintln!(
                "warning: could not check the running rho daemon: {error:#}; run `rho daemon stop` if the installer cannot replace rho"
            );
        })
        .ok();
    match plan {
        Plan::Run { git_ref } => run_update_command(method, &git_ref).await?,
        Plan::Print { git_ref, why } => {
            println!("{}", why.why());
            println!("copy and run this command yourself to update:");
            println!("{}", method.update_command(&git_ref)?);
            // Nothing is installed yet for the daemon to follow.
            return Ok(());
        }
        Plan::InPlace(update) => update_in_place(method, &update, &mut terminal).await?,
    }
    if let Some(watched) = watched {
        if let Err(error) = watched.follow(&mut output).await {
            eprintln!(
                "warning: could not follow the running rho daemon: {error:#}; `rho daemon restart` moves it to the updated rho"
            );
        }
    }
    Ok(())
}

/// Replaces the running rho, installed by `method`, with `update`'s
/// release, saying so to `report`.
async fn update_in_place(
    method: InstallMethod,
    update: &UpdateInfo,
    report: &mut impl Report,
) -> anyhow::Result<()> {
    let installed = current_exe().context("could not find the rho executable")?;
    let aside = in_place::update(update, &installed, report).await.with_context(|| {
        // The daemon still runs the installed rho, which the install script
        // cannot write over.
        format!(
            "could not update rho in place; to update by hand, run `rho daemon stop` once its work is done, then: {}",
            method
                .update_command(&install_script_ref(update.latest_tag.clone()))
                .unwrap_or_default()
        )
    })?;
    report.say(&format!(
        "installed rho v{} at {}; rho removes the previous one, now {}, once nothing runs it",
        update.latest_version,
        installed.display(),
        aside.display()
    ));
    Ok(())
}

#[cfg(windows)]
async fn run_update_command(method: InstallMethod, _git_ref: &str) -> anyhow::Result<()> {
    // Unreachable: on Windows `InstallMethod::updater` chooses
    // `Updater::Command` only for the daemon's update of a Scoop install.
    anyhow::bail!("rho runs no {} update command on Windows", method.label())
}

#[cfg(not(windows))]
async fn run_update_command(method: InstallMethod, git_ref: &str) -> anyhow::Result<()> {
    let status = update_command(method, git_ref, &Lookups::OfThisProcess, None)?
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .await
        .with_context(|| format!("failed to run {} update command", method.label()))?;

    if !status.success() {
        anyhow::bail!("{} update command exited with {status}", method.label());
    }
    Ok(())
}

/// What `rho update` does for `method`, as the update notice says it.
fn update_action_label(method: InstallMethod) -> &'static str {
    match method.updater(By::RhoUpdate) {
        Updater::Command | Updater::InPlace => "update",
        Updater::PrintsCommand(_) => "show the update command",
    }
}

/// The command that updates rho installed by `method`, pinned to `git_ref`,
/// naming what `lookups` found. It runs with `environment` alone when
/// given, as the daemon's update runs it in the user's login environment,
/// and with this process's otherwise.
#[cfg(not(windows))]
fn update_command(
    method: InstallMethod,
    git_ref: &str,
    lookups: &Lookups,
    environment: Option<&ClientEnvironment>,
) -> anyhow::Result<Command> {
    let program = |name: &str| {
        let mut command = Command::new(name);
        if let Some(environment) = environment {
            command.env_clear().envs(environment.iter());
        }
        command
    };
    Ok(match method {
        InstallMethod::Mise => {
            // Never a bare `mise upgrade`, which would upgrade every tool.
            let tool = lookups.mise_tool()?;
            let mut command = program("mise");
            command.args(["upgrade", "--global", tool]);
            command
        }
        InstallMethod::Pacman => {
            let mut command = program("sudo");
            command.args(["pacman", "-Sy", PACMAN_PACKAGE_TARGET]);
            command
        }
        InstallMethod::Dnf => {
            let mut command = program("sudo");
            command.args(["dnf", "upgrade", "--refresh", DNF_PACKAGE]);
            command
        }
        InstallMethod::Cargo | InstallMethod::Scoop | InstallMethod::ScoopGlobal => {
            let mut command = program("sh");
            command.args(["-c", &method.update_command_in(git_ref, lookups)?]);
            command
        }
        InstallMethod::Script => script_update_command(git_ref, program("sh")),
    })
}

/// Whether the running rho is in `~/.local/bin`, or a link leads from there
/// to its directory, so the installer replaces it.
fn rho_is_where_the_installer_writes() -> bool {
    let real = |dir: PathBuf| std::fs::canonicalize(dir).ok();
    let installer =
        rho_other_agents::paths::home_dir().and_then(|home| real(home.join(".local/bin")));
    installer.is_some() && installer == current_exe_parent().and_then(real)
}

/// The command that replaces the rho in the Cargo root `root`, or in Cargo's
/// default one, with the installer's ([`InstallMethod::leaves_cargo`]).
/// `same_directory` is [`rho_is_where_the_installer_writes`].
fn leave_cargo_command_display(root: Option<&Path>, same_directory: bool) -> String {
    let uninstall = format!("cargo uninstall{} {CRATE_NAME}", cargo_root_flag(root));
    if cfg!(windows) {
        return format!(
            "irm https://matthewyjiang.github.io/rho/install.ps1 | iex; if ($?) {{ {uninstall} }}"
        );
    }
    // Not `curl | sh`, which succeeds when the download fails.
    let download = "script=$(curl -fsSL https://matthewyjiang.github.io/rho/install.sh)";
    let install = "RHO_INSTALL_DIR=~/.local/bin sh -c \"$script\"";
    if same_directory {
        // `cargo uninstall` would remove the new rho, so it goes first.
        return format!("{download} && {uninstall} && {install}");
    }
    // Cargo's rho goes only once the new one runs.
    format!("{download} && {install} && ~/.local/bin/rho --version && {uninstall}")
}

/// The command that builds the release `tag` into the Cargo root `root`, or
/// into Cargo's default one.
fn cargo_build_command_display(tag: &str, root: Option<&Path>) -> String {
    format!(
        "cargo install --git {REPOSITORY} --tag {tag} --locked{} {CRATE_NAME}",
        cargo_root_flag(root)
    )
}

fn cargo_root_flag(root: Option<&Path>) -> String {
    root.map(|root| format!(" --root {}", shell_quote_path(root)))
        .unwrap_or_default()
}

// `mise upgrade` keeps the tool's configured version request, so a pinned
// version stays pinned and `latest` moves to the newest release. `--global`
// (mise 2026.10.7+) upgrades the global request rather than one a project
// config in the current directory sets for the same tool.
fn mise_update_command_display(tool: &str) -> String {
    format!("mise upgrade --global {}", shell_quote(tool))
}

fn pacman_update_command_display() -> String {
    format!("sudo pacman -Sy {PACMAN_PACKAGE_TARGET}")
}

// `--refresh` expires cached metadata first, so a release published within
// the repo's `metadata_expire` window is visible.
fn dnf_update_command_display() -> String {
    format!("sudo dnf upgrade --refresh {DNF_PACKAGE}")
}

#[cfg(windows)]
fn script_update_command_display(git_ref: &str) -> String {
    let ps1 = script_install_ps1_command(git_ref);
    let Some(install_dir) = current_exe_parent() else {
        return format!(
            "powershell -NoProfile -ExecutionPolicy Bypass -Command {}",
            powershell_quote(&ps1)
        );
    };
    format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -Command {command}",
        command = powershell_quote(&format!(
            "$env:RHO_INSTALL_DIR={}; {ps1}",
            powershell_quote_path(&install_dir)
        ))
    )
}

#[cfg(not(windows))]
fn script_update_command_display(git_ref: &str) -> String {
    let command = format!("sh -c {}", shell_quote(&script_install_sh_command(git_ref)));
    let Some(install_dir) = current_exe_parent() else {
        return command;
    };
    format!(
        "RHO_INSTALL_DIR={} {command}",
        shell_quote_path(&install_dir)
    )
}

/// `sh`, as `command`, running the install script pinned to `git_ref`.
#[cfg(not(windows))]
fn script_update_command(git_ref: &str, mut command: Command) -> Command {
    command.args(["-c", &script_install_sh_command(git_ref)]);
    if let Some(install_dir) = current_exe_parent() {
        command.env("RHO_INSTALL_DIR", install_dir);
    }
    command
}

pub fn detect_install_method() -> InstallMethod {
    detect_install_method_in(&ThisProcess)
}

/// [`detect_install_method`], asking `probe` what detection asks. The
/// `RHO_INSTALL_METHOD` override is this process's own all the same: a
/// daemon's is what its service, or its test, set.
fn detect_install_method_in(probe: &impl Probe) -> InstallMethod {
    if let Ok(method) = std::env::var("RHO_INSTALL_METHOD") {
        match installation::install_hint(&method) {
            InstallHint::Cargo => return InstallMethod::Cargo,
            InstallHint::Pacman => return InstallMethod::Pacman,
            InstallHint::Dnf => return InstallMethod::Dnf,
            InstallHint::Scoop(ScoopInstallScope::User) => return InstallMethod::Scoop,
            InstallHint::Scoop(ScoopInstallScope::Global) => return InstallMethod::ScoopGlobal,
            InstallHint::Script => return InstallMethod::Script,
            InstallHint::Unknown => {}
        }
    }

    match current_exe()
        .ok()
        .as_deref()
        .and_then(|path| installation::detect_in(path, probe).managed)
    {
        Some(ManagedInstallation::Cargo { .. }) => InstallMethod::Cargo,
        Some(ManagedInstallation::Mise { .. }) => InstallMethod::Mise,
        Some(ManagedInstallation::Pacman) => InstallMethod::Pacman,
        Some(ManagedInstallation::Dnf) => InstallMethod::Dnf,
        Some(ManagedInstallation::Scoop(ScoopInstallScope::User)) => InstallMethod::Scoop,
        Some(ManagedInstallation::Scoop(ScoopInstallScope::Global)) => InstallMethod::ScoopGlobal,
        None => InstallMethod::Script,
    }
}

/// This process's executable, which `rho update` updates and finds how it
/// was installed from. On Linux the OS names it `<path> (deleted)` once an
/// installer replaced the file, as a daemon that updated finds it while it
/// waits to restart; the installed path is `<path>` all the same.
fn current_exe() -> std::io::Result<PathBuf> {
    let path = std::env::current_exe()?;
    let installed = path
        .to_str()
        .and_then(|path| path.strip_suffix(" (deleted)"));
    Ok(match installed {
        Some(installed) if cfg!(target_os = "linux") => PathBuf::from(installed),
        _ => path,
    })
}

fn current_exe_parent() -> Option<PathBuf> {
    current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
}

/// The mise tool that installed the running executable. Looked up once, since
/// `rho update` both prints and runs the command.
fn current_mise_tool() -> anyhow::Result<&'static str> {
    static TOOL: OnceLock<Result<String, String>> = OnceLock::new();
    TOOL.get_or_init(|| mise_tool_in(&ThisProcess).map_err(|err| format!("{err:#}")))
        .as_deref()
        .map_err(|err| anyhow::anyhow!("could not find the mise tool that installed rho: {err}"))
}

/// The mise tool that installed the running executable, as `probe` finds
/// it, looked up each time.
fn mise_tool_in(probe: &impl Probe) -> anyhow::Result<String> {
    let current_exe = current_exe()?;
    let Some(ManagedInstallation::Mise { install_path }) =
        installation::detect_in(&current_exe, probe).managed
    else {
        anyhow::bail!("{current_exe:?} is not in a mise installs directory");
    };
    installation::mise_tool(&install_path, probe)
}

fn current_cargo_update_root() -> Option<PathBuf> {
    cargo_update_root_in(&ThisProcess)
}

/// The Cargo root holding the running executable that `cargo install
/// --root` needs, as `probe` finds it: none for Cargo's default one.
fn cargo_update_root_in(probe: &impl Probe) -> Option<PathBuf> {
    let current_exe = current_exe().ok()?;
    cargo_update_root_for_exe(&current_exe, |root| {
        cargo_install_root_contains_crate(root, probe)
    })
}

fn shell_quote_path(path: &Path) -> String {
    shell_quote(&path.to_string_lossy())
}

fn shell_quote(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }
    if value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-'))
    {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

#[cfg(windows)]
fn powershell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(windows)]
fn powershell_quote_path(path: &Path) -> String {
    powershell_quote(&path.to_string_lossy())
}

pub(crate) fn release_tag_to_version(tag: &str) -> Option<String> {
    let version = tag.strip_prefix(RELEASE_TAG_PREFIX)?.trim();
    parse_version(version)
        .is_some()
        .then(|| version.to_string())
}

/// Whether `candidate` is a later version than `current`, by semantic
/// version precedence: a pre-release such as `3.0.0-alpha.dev` is older
/// than `3.0.0-beta.1` and `3.0.0`, and newer than every `2.x`. Build metadata is ignored, and a
/// version that does not parse is never newer or older.
pub(crate) fn version_is_newer(candidate: &str, current: &str) -> bool {
    let Some(candidate) = parse_version(candidate) else {
        return false;
    };
    let Some(current) = parse_version(current) else {
        return false;
    };
    candidate > current
}

/// Whether `version` carries a pre-release tag, such as `3.0.0-alpha.dev`.
pub(crate) fn is_prerelease(version: &str) -> bool {
    parse_version(version).is_some_and(|version| matches!(version.stage, Stage::PreRelease(_)))
}

/// A parsed version. The derived order is semantic version precedence: the
/// numeric core first, then the stage.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version {
    core: Vec<u64>,
    stage: Stage,
}

/// Variant order is precedence: every pre-release of a core precedes its
/// release.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    PreRelease(Vec<PreReleaseIdentifier>),
    Release,
}

/// One dot-separated part of a pre-release tag. Variant order is precedence:
/// numeric identifiers compare as numbers and precede text ones.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum PreReleaseIdentifier {
    Numeric(u64),
    Text(String),
}

fn parse_version(version: &str) -> Option<Version> {
    let version = version.trim().trim_start_matches('v');
    let version = version
        .split_once('+')
        .map_or(version, |(version, _)| version);
    let (core, pre_release) = match version.split_once('-') {
        Some((core, pre_release)) => (core, Some(pre_release)),
        None => (version, None),
    };
    let core = core
        .split('.')
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let stage = match pre_release {
        Some(pre_release) => Stage::PreRelease(
            pre_release
                .split('.')
                .map(|identifier| match identifier.parse() {
                    Ok(number) => PreReleaseIdentifier::Numeric(number),
                    Err(_) => PreReleaseIdentifier::Text(identifier.to_owned()),
                })
                .collect(),
        ),
        None => Stage::Release,
    };
    Some(Version { core, stage })
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
