#[cfg(not(windows))]
use std::process::Stdio;
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};

use crate::app::daemon_install::{self, Installed};
use crate::installation::{
    self, cargo_install_root_contains_crate, cargo_update_root_for_exe, InstallHint,
    ManagedInstallation, ScoopInstallScope,
};
use anyhow::Context;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, USER_AGENT};
use serde::{Deserialize, Serialize};
#[cfg(not(windows))]
use tokio::process::Command;

#[path = "update_check.rs"]
mod check;
#[path = "update_in_place.rs"]
mod in_place;
pub(crate) use check::{run_check, CheckFormat};
#[cfg(windows)]
pub(crate) use in_place::remove_update_leftovers;

const RELEASES_URL: &str = "https://api.github.com/repos/matthewyjiang/rho/releases";
// GitHub documents 100 as the maximum releases page size. Use it so old drafts
// or releases for sibling workspace crates cannot hide the latest app release.
const RELEASES_PER_PAGE: u64 = 100;
const CRATE_NAME: &str = "rho-coding-agent";
const RELEASE_TAG_PREFIX: &str = "rho-coding-agent-v";
const PACMAN_PACKAGE_TARGET: &str = "mjiang-extras/rho-coding-agent";
const DNF_PACKAGE: &str = "rho-coding-agent";
const SCOOP_PACKAGE: &str = "rho";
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

    /// How `rho update` installs a release for this method on this
    /// platform.
    fn updater(self) -> Updater {
        if !cfg!(windows) {
            return Updater::Command;
        }
        match self {
            Self::Script => Updater::InPlace,
            Self::Cargo
            | Self::Mise
            | Self::Pacman
            | Self::Dnf
            | Self::Scoop
            | Self::ScoopGlobal => Updater::PrintsCommand,
        }
    }

    /// Where this method's update puts the new rho, which decides whether
    /// a running daemon can re-execute it in place.
    fn installs(self) -> Installed {
        match self.updater() {
            Updater::InPlace => return Installed::MovingTheRunningAside,
            Updater::Command | Updater::PrintsCommand => {}
        }
        match self {
            Self::Cargo | Self::Pacman | Self::Dnf | Self::Script => Installed::OverTheExecutable,
            Self::Mise | Self::Scoop | Self::ScoopGlobal => Installed::AtAnotherPath,
        }
    }

    /// Whether `rho update` needs a person at a terminal to finish: pacman
    /// and dnf ask for sudo's password, and where rho only prints the
    /// command, a person runs it.
    fn needs_terminal(self) -> bool {
        match self.updater() {
            Updater::PrintsCommand => true,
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
        Ok(match self {
            Self::Cargo => cargo_update_command_display(),
            Self::Mise => mise_update_command_display(current_mise_tool()?),
            Self::Pacman => pacman_update_command_display(),
            Self::Dnf => dnf_update_command_display(),
            Self::Scoop => scoop_update_command_display(ScoopInstallScope::User),
            Self::ScoopGlobal => scoop_update_command_display(ScoopInstallScope::Global),
            Self::Script => script_update_command_display(git_ref),
        })
    }
}

/// How `rho update` installs a release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Updater {
    /// Runs the install method's update command.
    Command,
    /// Downloads the release and replaces its own executable
    /// (`update_in_place.rs`): the install script's rho on Windows, where
    /// running the script meant a hidden PowerShell (rho#106).
    InPlace,
    /// Prints the install method's command for a person to run: package
    /// managers on Windows.
    PrintsCommand,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

fn latest_app_release_tag(releases: &[Release]) -> Option<&str> {
    releases
        .iter()
        .find(|release| {
            !release.draft
                && !release.prerelease
                && release_tag_to_version(&release.tag_name).is_some()
        })
        .map(|release| release.tag_name.as_str())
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

/// What `rho update` does, once it looked up the latest release.
enum Plan {
    /// Runs the install method's command, pinned to `git_ref`.
    Run { git_ref: String },
    /// Prints the install method's command, pinned to `git_ref`.
    Print { git_ref: String },
    /// Replaces the running rho with the release.
    InPlace(UpdateInfo),
}

impl Plan {
    /// `latest` is the release when one is newer, or why it could not be
    /// looked up. Only the in-place update fails without it: a command
    /// goes on, pinned to `main`.
    fn new(method: InstallMethod, latest: anyhow::Result<UpdateInfo>) -> anyhow::Result<Self> {
        let git_ref = |latest: anyhow::Result<UpdateInfo>| match latest {
            Ok(update) => install_script_ref(update.latest_tag),
            Err(err) => {
                eprintln!("warning: could not check latest release: {err}");
                println!("continuing with {} update command.", method.label());
                "main".to_string()
            }
        };
        Ok(match method.updater() {
            Updater::Command => Self::Run {
                git_ref: git_ref(latest),
            },
            Updater::PrintsCommand => Self::Print {
                git_ref: git_ref(latest),
            },
            Updater::InPlace => {
                Self::InPlace(latest.context("could not check the latest rho release")?)
            }
        })
    }
}

pub async fn run_update(current_version: &str) -> anyhow::Result<()> {
    let method = detect_install_method();
    println!("detected install method: {}", method.label());

    let latest = match latest_release(current_version).await {
        Ok(update) if update.is_available() => {
            println!(
                "rho v{} is available (current v{}).",
                update.latest_version, update.current_version
            );
            Ok(update)
        }
        Ok(_) => {
            println!("rho is up to date (v{current_version}).");
            return Ok(());
        }
        Err(err) => Err(err),
    };
    let plan = Plan::new(method, latest)?;

    match &plan {
        Plan::Run { git_ref } | Plan::Print { git_ref } => {
            println!("update command: {}", method.update_command(git_ref)?);
        }
        Plan::InPlace(_) => {}
    }
    match method {
        InstallMethod::Pacman => println!("pacman may prompt for your sudo password."),
        InstallMethod::Dnf => println!("dnf may prompt for your sudo password."),
        InstallMethod::Mise => {
            println!("mise upgrades within your configured version request; a pinned version stays pinned.")
        }
        InstallMethod::Cargo
        | InstallMethod::Scoop
        | InstallMethod::ScoopGlobal
        | InstallMethod::Script => {}
    }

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
        Plan::Print { git_ref } => {
            println!(
                "automatic updates are disabled on Windows to avoid launching background shells that can trigger security software."
            );
            println!("copy and run this command yourself to update:");
            println!("{}", method.update_command(&git_ref)?);
        }
        Plan::InPlace(update) => update_in_place(method, &update).await?,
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
/// release.
async fn update_in_place(method: InstallMethod, update: &UpdateInfo) -> anyhow::Result<()> {
    let installed = std::env::current_exe().context("could not find the rho executable")?;
    let aside = in_place::update(update, &installed).await.with_context(|| {
        // The daemon still runs the installed rho, which the install script
        // cannot write over.
        format!(
            "could not update rho in place; to update by hand, run `rho daemon stop` once its work is done, then: {}",
            method
                .update_command(&install_script_ref(update.latest_tag.clone()))
                .unwrap_or_default()
        )
    })?;
    println!(
        "installed rho v{} at {}; rho removes the previous one, now {}, once nothing runs it",
        update.latest_version,
        installed.display(),
        aside.display()
    );
    Ok(())
}

#[cfg(windows)]
async fn run_update_command(method: InstallMethod, _git_ref: &str) -> anyhow::Result<()> {
    // Unreachable: `InstallMethod::updater` never chooses `Updater::Command`
    // on Windows, which spawns no update command.
    anyhow::bail!("rho runs no {} update command on Windows", method.label())
}

#[cfg(not(windows))]
async fn run_update_command(method: InstallMethod, git_ref: &str) -> anyhow::Result<()> {
    let status = update_command(method, git_ref)?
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
    match method.updater() {
        Updater::Command | Updater::InPlace => "update",
        Updater::PrintsCommand => "show the update command",
    }
}

#[cfg(not(windows))]
fn update_command(method: InstallMethod, git_ref: &str) -> anyhow::Result<Command> {
    Ok(match method {
        InstallMethod::Cargo => {
            let mut command = Command::new("cargo");
            command.args(["install", CRATE_NAME, "--locked"]);
            if let Some(root) = current_cargo_update_root() {
                command.arg("--root").arg(root);
            }
            command
        }
        InstallMethod::Mise => {
            // Never a bare `mise upgrade`, which would upgrade every tool.
            let tool = current_mise_tool()?;
            let mut command = Command::new("mise");
            command.args(["upgrade", "--global", tool]);
            command
        }
        InstallMethod::Pacman => {
            let mut command = Command::new("sudo");
            command.args(["pacman", "-Sy", PACMAN_PACKAGE_TARGET]);
            command
        }
        InstallMethod::Dnf => {
            let mut command = Command::new("sudo");
            command.args(["dnf", "upgrade", "--refresh", DNF_PACKAGE]);
            command
        }
        InstallMethod::Scoop | InstallMethod::ScoopGlobal => {
            let mut command = Command::new("sh");
            command.args(["-c", &method.update_command(git_ref)?]);
            command
        }
        InstallMethod::Script => script_update_command(git_ref),
    })
}

fn cargo_update_command_display() -> String {
    let mut command = format!("cargo install {CRATE_NAME} --locked");
    if let Some(root) = current_cargo_update_root() {
        command.push_str(" --root ");
        command.push_str(&shell_quote_path(&root));
    }
    command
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

fn scoop_update_command_display(scope: ScoopInstallScope) -> String {
    // Refresh Scoop/buckets first so a just-published release is visible even when
    // Scoop's own outdated check would still skip a bucket sync.
    match scope {
        ScoopInstallScope::User => format!("scoop update; scoop update {SCOOP_PACKAGE}"),
        ScoopInstallScope::Global => {
            format!("scoop update; scoop update -g {SCOOP_PACKAGE}")
        }
    }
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

#[cfg(not(windows))]
fn script_update_command(git_ref: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", &script_install_sh_command(git_ref)]);
    if let Some(install_dir) = current_exe_parent() {
        command.env("RHO_INSTALL_DIR", install_dir);
    }
    command
}

pub fn detect_install_method() -> InstallMethod {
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

    let current_exe = std::env::current_exe().ok();
    match current_exe
        .as_deref()
        .and_then(|path| installation::detect(path).managed)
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

fn current_exe_parent() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
}

/// The mise tool that installed the running executable. Looked up once, since
/// `rho update` both prints and runs the command.
fn current_mise_tool() -> anyhow::Result<&'static str> {
    static TOOL: OnceLock<Result<String, String>> = OnceLock::new();
    TOOL.get_or_init(|| {
        let current_exe = std::env::current_exe().map_err(|err| err.to_string())?;
        let Some(ManagedInstallation::Mise { install_path }) =
            installation::detect(&current_exe).managed
        else {
            return Err(format!(
                "{current_exe:?} is not in a mise installs directory"
            ));
        };
        installation::mise_tool(&install_path).map_err(|err| format!("{err:#}"))
    })
    .as_deref()
    .map_err(|err| anyhow::anyhow!("could not find the mise tool that installed rho: {err}"))
}

fn current_cargo_update_root() -> Option<PathBuf> {
    let current_exe = std::env::current_exe().ok()?;
    cargo_update_root_for_exe(&current_exe, cargo_install_root_contains_crate)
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

pub(crate) async fn latest_release_tag() -> anyhow::Result<String> {
    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static("rho-coding-agent"));
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/vnd.github+json"),
    );
    let client = crate::reqwest_client_builder()
        .default_headers(headers)
        .timeout(Duration::from_secs(10))
        .build()?;
    let mut page = 1_u64;
    loop {
        let releases = client
            .get(RELEASES_URL)
            .query(&[("per_page", RELEASES_PER_PAGE), ("page", page)])
            .send()
            .await?
            .error_for_status()?
            .json::<Vec<Release>>()
            .await?;
        if let Some(tag) = latest_app_release_tag(&releases) {
            return Ok(tag.to_string());
        }
        if releases.len() < RELEASES_PER_PAGE as usize {
            anyhow::bail!("GitHub releases did not include a published {CRATE_NAME} release");
        }
        page += 1;
    }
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
mod tests {
    use super::{
        install_script_ref, latest_app_release_tag, release_tag_to_version,
        scoop_update_command_display, version_is_newer, InstallMethod, Release, ScoopInstallScope,
    };

    #[test]
    fn install_script_ref_accepts_release_tags_and_rejects_shell_metacharacters() {
        assert_eq!(
            install_script_ref("rho-coding-agent-v1.13.0".into()),
            "rho-coding-agent-v1.13.0"
        );
        // A tag that would inject into `sh -c` falls back to the safe `main` ref.
        assert_eq!(install_script_ref("$(rm -rf ~)v1.0.0".into()), "main");
        assert_eq!(install_script_ref("v1.0.0; echo pwned".into()), "main");
        assert_eq!(install_script_ref(String::new()), "main");
    }

    // Covers: another workspace package's major release must not become a rho update.
    // Owner: update release selection
    #[test]
    fn selects_latest_published_app_release() {
        let releases = [
            Release {
                tag_name: "rho-providers-v3.0.0".into(),
                draft: false,
                prerelease: false,
            },
            Release {
                tag_name: "rho-coding-agent-v2.3.0".into(),
                draft: true,
                prerelease: false,
            },
            Release {
                tag_name: "rho-coding-agent-vbroken".into(),
                draft: false,
                prerelease: false,
            },
            Release {
                tag_name: "rho-coding-agent-v2.2.0".into(),
                draft: false,
                prerelease: false,
            },
        ];

        assert_eq!(
            latest_app_release_tag(&releases),
            Some("rho-coding-agent-v2.2.0")
        );
        assert_eq!(
            release_tag_to_version("rho-coding-agent-v2.2.0").as_deref(),
            Some("2.2.0")
        );
        assert_eq!(release_tag_to_version("rho-providers-v3.0.0"), None);
    }

    // Covers: a development build such as 3.0.0-alpha.dev is not offered
    // the last 2.x release as an update, is offered the 3.0.0 betas and
    // 3.0.0 once they ship, and is not newer or older than another build of
    // the same version.
    // Owner: pure unit
    #[test]
    fn orders_versions_by_semantic_precedence() {
        let cases = [
            ("0.12.3", "0.12.1", true),
            ("0.13.0", "0.12.9", true),
            ("0.12.1", "0.12.1", false),
            ("0.12.0", "0.12.1", false),
            ("2.33.1", "3.0.0-alpha.dev", false),
            ("3.0.0-alpha.dev", "2.33.1", true),
            ("3.0.0-alpha.dev", "3.0.0-alpha.dev", false),
            ("3.0.0-beta", "3.0.0-alpha.dev", true),
            ("3.0.0-beta.1", "3.0.0-alpha.dev", true),
            ("3.0.0-alpha.dev", "3.0.0-beta.1", false),
            ("3.0.0", "3.0.0-alpha.dev", true),
            ("3.0.0-alpha.dev", "3.0.0", false),
            ("3.0.0-beta.10", "3.0.0-beta.2", true),
            ("3.0.0-beta.1", "3.0.0-beta", true),
            ("3.0.0-beta.1", "3.0.0-1", true),
            ("3.0.0-beta+build.2", "3.0.0-beta+build.1", false),
            ("not-a-version", "3.0.0-alpha.dev", false),
            ("3.0.0-alpha.dev", "not-a-version", false),
        ];
        for (candidate, current, newer) in cases {
            assert_eq!(
                version_is_newer(candidate, current),
                newer,
                "{candidate} newer than {current}"
            );
        }
    }

    #[test]
    fn script_update_command_display_uses_platform_installer() {
        let command = InstallMethod::Script
            .update_command("rho-coding-agent-v1.2.3")
            .unwrap();

        // The install script is fetched from the targeted release tag, never
        // from mutable `main`.
        assert!(command.contains("rho-coding-agent-v1.2.3/scripts/install"));
        assert!(!command.contains("/main/scripts/install"));

        #[cfg(windows)]
        {
            assert!(command.contains("powershell"));
            assert!(command.contains("install.ps1"));
            assert!(!command.contains("install.sh"));
        }

        #[cfg(not(windows))]
        {
            assert!(command.contains("sh -c"));
            assert!(command.contains("install.sh"));
            assert!(!command.contains("install.ps1"));
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn script_update_command_display_preserves_curl_failure_status() {
        let command = InstallMethod::Script
            .update_command("rho-coding-agent-v1.2.3")
            .unwrap();

        assert!(command.contains("curl"));
        assert!(command.contains("--proto"));
        assert!(command.contains("-o"));
        assert!(command.contains("$tmp"));
        assert!(command.contains("exit $status"));
        assert!(!command.contains("| sh"));
    }

    #[test]
    fn scoop_update_command_refreshes_buckets_then_updates_rho() {
        for (scope, method, expected) in [
            (
                ScoopInstallScope::User,
                InstallMethod::Scoop,
                "scoop update; scoop update rho",
            ),
            (
                ScoopInstallScope::Global,
                InstallMethod::ScoopGlobal,
                "scoop update; scoop update -g rho",
            ),
        ] {
            assert_eq!(scoop_update_command_display(scope), expected);
            assert_eq!(method.update_command("main").unwrap(), expected);
        }
    }
}
