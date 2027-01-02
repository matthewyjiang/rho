//! What a person runs in place of the bridge and the MCP server as processes
//! of their own, now that the daemon serves both itself: said as one starts,
//! and by `rho update` of a service that runs one (#3537).
// NEXT_MAJOR(cli): remove `rho daemon serve --http` and `rho mcp serve --http`; the daemon's own listeners replace them.

use std::path::PathBuf;

use rho_daemon::{
    app::{
        daemon_http::{setup::bridge_service, setup_service::Installed},
        http_upgrade::own_args,
    },
    update::shell_quote,
};
use rho_daemon_link::daemon::{
    find_services, xml_unescape, ServiceFiles, ServiceManager, LAUNCHD_LABEL, SYSTEMD_UNIT,
    TASK_FOLDER,
};

const MORE: &str = "https://matthewyjiang.github.io/rho/daemon#from-separate-services";

/// A server that runs as a process of its own.
#[derive(Clone, Copy)]
pub(super) enum Server {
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

/// Says that this process, which is `server`, is deprecated, and what to run.
pub(super) fn note_deprecated(server: Server) {
    let (command, what, this) = match server {
        Server::Bridge => ("rho daemon serve --http", "the bridge", "bridge"),
        Server::Mcp => ("rho mcp serve --http", "MCP", "server"),
    };
    if !has_service_manager() {
        eprintln!("`{command}` is deprecated and will be removed in Rho 4.0. Keep using it on this machine for now: its replacement requires a service manager until Rho 4.0. See {MORE}");
        return;
    }
    let instead = match server {
        Server::Bridge if rho_runs_the_bridge().is_some() => {
            "Run `rho daemon service on` to switch".to_owned()
        }
        Server::Bridge | Server::Mcp => {
            let setup = server.setup_for(&quoted(own_args()));
            let setup = setup.unwrap_or_else(|| server.setup().to_owned());
            format!("Stop this {this}, then run `{setup}`")
        }
    };
    eprintln!("`{command}` is deprecated and will be removed in Rho 4.0; the daemon now serves {what} directly. {instead}. See {MORE}");
}

/// Whether a setup can install its service here, which a container can't.
fn has_service_manager() -> bool {
    // As sd_booted(3) tells.
    let systemd = || std::path::Path::new("/run/systemd/system").exists();
    bridge_service().is_ok() && (cfg!(not(target_os = "linux")) || systemd())
}

/// The service an earlier setup installed, which runs the bridge alone.
fn rho_runs_the_bridge() -> Option<&'static str> {
    let (service, _home) = bridge_service().ok()?;
    matches!(Installed::of(&service), Ok(Installed::Bridge(_))).then_some(service.unit)
}

/// What to say of each service that runs a server of its own.
pub(super) fn service_notes() -> impl Iterator<Item = String> {
    let bridge = match rho_runs_the_bridge() {
        Some(unit) => Some(format!("{unit} runs the bridge as a separate process, which stops working in Rho 4.0. Run `rho daemon service on` to let the daemon serve it instead; your devices will reconnect automatically.")),
        None => bridge_service()
            .ok()
            .filter(|(service, _home)| matches!(Installed::of(service), Ok(Installed::ByHand)))
            .map(|(service, _home)| saved_by_hand(&service, Server::Bridge)),
    };
    bridge.into_iter().chain(mcp_service_note())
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
    format!("{unit} runs {what} as a separate process, which stops working in Rho 4.0. {then}")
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
            (program.to_owned(), args.to_owned())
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
#[path = "separate_servers_tests.rs"]
mod tests;
