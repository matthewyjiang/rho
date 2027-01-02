//! What is left of `rho daemon serve --http` and `rho mcp serve --http`, the
//! bridge and the MCP server as processes of their own, which the daemon
//! replaced in 4.0. An old server restarts into these once `rho update`
//! replaced it, and an old service runs them until it is moved. They move the
//! service rho wrote, and say what to run in place of any other.
// NEXT_MAJOR(cli): remove this module but for `mcp_service_note`, with the two commands' hidden arguments.

use std::path::PathBuf;

use anyhow::Context as _;
use rho_daemon::{
    app::daemon_http::{
        setup::{bridge_service, installed_rho},
        setup_service::Installed,
    },
    update::shell_quote,
};
use rho_daemon_link::daemon::{
    find_services, xml_unescape, ServiceFiles, ServiceManager, LAUNCHD_LABEL, SYSTEMD_UNIT,
    TASK_FOLDER,
};

/// A server that ran as a process of its own.
#[derive(Clone, Copy)]
enum Server {
    Bridge,
    Mcp,
}

impl Server {
    /// What sets the daemon up to serve it.
    fn setup(self) -> &'static str {
        match self {
            Self::Bridge => "rho daemon bridge setup",
            Self::Mcp => "rho mcp setup",
        }
    }

    /// The setup that replaces `rho` with these `args`, as a shell reads them:
    /// the same options, `--config` before the command too. `None` where they
    /// run something else.
    fn setup_for(self, args: &str) -> Option<String> {
        let (serve, setup) = match self {
            Self::Bridge => (" daemon serve ", " daemon bridge setup "),
            Self::Mcp => (" mcp serve ", " mcp setup "),
        };
        let command = format!("rho {args}");
        let (before, options) = command.split_once(serve)?;
        Some(format!("{before}{setup}{}", options.trim()))
    }
}

/// `args`, for a shell.
fn quoted<S: AsRef<str>>(args: impl IntoIterator<Item = S>) -> String {
    let quoted = args.into_iter().map(|arg| shell_quote(arg.as_ref()));
    quoted.collect::<Vec<_>>().join(" ")
}

/// `rho daemon serve`: has the daemon serve the bridge where the service an
/// earlier setup wrote runs this, as `rho daemon service on` does.
pub(super) async fn daemon_serve() -> anyhow::Result<()> {
    let service = bridge_service().ok().map(|(service, _home)| service);
    let installed = service.as_ref().map(Installed::of).transpose()?;
    match (service, installed) {
        (Some(_), Some(Installed::Bridge(_))) => move_the_bridge().await,
        (Some(service), Some(Installed::ByHand)) => {
            anyhow::bail!("{}", saved_by_hand(&service, Server::Bridge))
        }
        _ => Err(removed("rho daemon serve --http", Server::Bridge)),
    }
}

/// `rho mcp serve --http`.
pub(super) fn mcp_serve_http() -> anyhow::Error {
    match mcp_service_note() {
        Some(note) => anyhow::anyhow!(note),
        None => removed("rho mcp serve --http", Server::Mcp),
    }
}

fn removed(command: &str, server: Server) -> anyhow::Error {
    let setup = server.setup_for(&quoted(own_args()));
    let setup = setup.unwrap_or_else(|| server.setup().to_owned());
    let what = match server {
        Server::Bridge => "the bridge",
        Server::Mcp => "MCP",
    };
    anyhow::anyhow!("`{command}` was removed in Rho 4.0 because the daemon serves {what} directly; run `{setup}`")
}

/// The arguments a person gave this process, without the ones an earlier rho
/// restarting in place added.
fn own_args() -> Vec<String> {
    let mut args = std::env::args().skip(1);
    let mut own = Vec::new();
    while let Some(arg) = args.next() {
        if ["--listener-fd", "--predecessor", "--copy-of"].contains(&arg.as_str()) {
            args.next();
        } else {
            own.push(arg);
        }
    }
    own
}

/// Runs `rho daemon service on` in a process of its own: it stops the service
/// this process is of. A failed move is tried again as the service restarts
/// this.
async fn move_the_bridge() -> anyhow::Result<()> {
    let rho = installed_rho()?;
    let mut moving = std::process::Command::new(rho);
    moving.args(["daemon", "service", "on"]);
    #[cfg(unix)]
    {
        close_handed_socket()?;
        rho_tools::process_session::start_in_own_session(&mut moving);
    }
    // Without the task's console, which ends with it.
    #[cfg(windows)]
    {
        use std::{os::windows::process::CommandExt as _, process::Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        moving.creation_flags(CREATE_NO_WINDOW);
        moving.stdout(Stdio::null()).stderr(Stdio::null());
    }
    let moved = tokio::process::Command::from(moving).status().await;
    let moved = moved.context("could not run `rho daemon service on`")?;
    anyhow::ensure!(moved.success(), "`rho daemon service on` failed ({moved})");
    Ok(())
}

/// Closes the listening socket an earlier rho handed this process
/// (`--listener-fd`), so that the daemon can listen there.
#[cfg(unix)]
fn close_handed_socket() -> anyhow::Result<()> {
    let mut handed = std::env::args().skip_while(|arg| arg != "--listener-fd");
    if let Some(fd) = handed.nth(1) {
        drop(rho_daemon_link::daemon::adopt(fd.parse()?)?);
    }
    Ok(())
}

/// What to say of an MCP server that runs as a service of its own, which a
/// person saved: rho leaves it alone.
pub(super) fn mcp_service_note() -> Option<String> {
    let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let services = find_services(&rho_other_agents::paths::home_dir()?, xdg_config_home);
    let mut services = services.into_iter();
    let service = services.find(|service| [SYSTEMD_UNIT, LAUNCHD_LABEL].contains(&service.unit))?;
    Some(saved_by_hand(&service, Server::Mcp))
}

fn saved_by_hand(service: &ServiceFiles, server: Server) -> String {
    let (unit, file) = (service.unit, service.definition.display());
    let what = match server {
        Server::Bridge => "a bridge",
        Server::Mcp => "an MCP server",
    };
    let remove = match service.manager {
        ServiceManager::Systemd => format!("`systemctl --user disable --now {unit}; rm '{file}'`"),
        ServiceManager::Launchd => format!("`launchctl bootout gui/$(id -u)/{unit}; rm '{file}'`"),
        // Two steps, as Command Prompt and PowerShell share no way to chain them.
        ServiceManager::TaskScheduler => {
            format!("`schtasks /delete /tn {TASK_FOLDER}{unit} /f` and delete {file}")
        }
    };
    let what_runs = match service.manager {
        ServiceManager::Systemd | ServiceManager::Launchd => "the service",
        ServiceManager::TaskScheduler => "the scheduled task",
    };
    let setup = server.setup();
    let replacement = service
        .read()
        .ok()
        .and_then(|text| setup_in(service.manager, server, &text));
    let then = match replacement {
        Some(command) => format!("Remove it with {remove}, then run `{command}`."),
        None => format!("Note the options in {file}, remove {what_runs} with {remove}, then run `{setup}` with those options."),
    };
    format!("{unit} runs {what} as a separate process, which Rho 4.0 removed. {then}")
}

/// The setup that replaces what `text`, a service a person saved, runs;
/// `None` where that is not rho itself, such as a script or a shell, or needs
/// what only the service manager fills in.
fn setup_in(manager: ServiceManager, server: Server, text: &str) -> Option<String> {
    let (program, args) = match manager {
        // systemd quotes as a shell does.
        ServiceManager::Systemd => {
            let text = text.replace("\\\n", " ");
            let start = text
                .lines()
                .find_map(|line| line.strip_prefix("ExecStart="))?;
            let (program, args) = start.trim().split_once(' ')?;
            if args.contains(['%', '$']) {
                return None;
            }
            (program.trim_matches('"').to_owned(), args.to_owned())
        }
        ServiceManager::Launchd => {
            let (_, arguments) = text.split_once("<key>ProgramArguments</key>")?;
            let (arguments, _) = arguments.split_once("</array>")?;
            let arguments = arguments.split("<string>").skip(1);
            let mut arguments = arguments
                .filter_map(|argument| argument.split_once("</string>"))
                .map(|(argument, _)| xml_unescape(argument));
            (arguments.next()?, quoted(arguments))
        }
        ServiceManager::TaskScheduler => return None,
    };
    let runs_rho = program.rsplit('/').next() == Some("rho");
    runs_rho.then(|| server.setup_for(&args)).flatten()
}

#[cfg(test)]
#[path = "removed_servers_tests.rs"]
mod tests;
