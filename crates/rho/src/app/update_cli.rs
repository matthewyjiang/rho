//! `rho update` and `rho update --check`, run from a terminal. The first
//! installs the latest release as `rho_daemon::update` plans it; the second only
//! prints what it would do.

#[cfg(not(windows))]
use std::process::Stdio;

use anyhow::Context;

use rho_daemon::{
    daemon_install,
    update::{
        announce, detect_install_method, latest_release, prepare, update_in_place, By,
        InstallMethod, Lookups, Plan, Report, UpdateCheck, Updater,
    },
};

/// How `rho update --check` prints its report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CheckFormat {
    /// A short summary for a person.
    Text,
    /// One JSON object, `UpdateCheck`, for a program.
    Json,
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

#[cfg(windows)]
async fn run_update_command(method: InstallMethod, _git_ref: &str) -> anyhow::Result<()> {
    // Unreachable: on Windows `InstallMethod::updater` chooses
    // `Updater::Command` only for the daemon's update of a Scoop install.
    anyhow::bail!("rho runs no {} update command on Windows", method.label())
}

#[cfg(not(windows))]
async fn run_update_command(method: InstallMethod, git_ref: &str) -> anyhow::Result<()> {
    let status =
        rho_daemon::update::update_command(method, git_ref, &Lookups::OfThisProcess, None)?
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

/// Runs `rho update --check`. Unlike `rho update`, which goes on without the
/// release, a failed lookup is an error: the check has nothing else to report.
pub(crate) async fn run_check(current_version: &str, format: CheckFormat) -> anyhow::Result<()> {
    let update = latest_release(current_version)
        .await
        .context("could not check the latest rho release")?;
    let check = UpdateCheck::new(
        update,
        detect_install_method(),
        By::RhoUpdate,
        &Lookups::OfThisProcess,
    )?;
    match format {
        CheckFormat::Json => println!("{}", serde_json::to_string(&check)?),
        CheckFormat::Text => print_summary(&check),
    }
    Ok(())
}

fn print_summary(check: &UpdateCheck) {
    println!("install method: {}", check.method.label());
    let Some(command) = &check.command else {
        println!(
            "rho is up to date (v{}, latest release v{}).",
            check.current, check.latest
        );
        return;
    };
    println!(
        "rho v{} is available (current v{}).",
        check.latest, check.current
    );
    println!("update command: {command}");
    match check.method.updater(By::RhoUpdate) {
        Updater::PrintsCommand(why) => {
            println!("{}", why.why());
            println!("run the update command to install it.");
        }
        Updater::Command if check.needs_terminal => {
            println!("run `rho update` in a terminal to install it.")
        }
        Updater::Command | Updater::InPlace => println!("run `rho update` to install it."),
    }
}
