//! What a person runs in place of the bridge and the MCP server as processes
//! of their own, now that the daemon serves both itself: said as one starts,
//! and by `rho update` of a service that runs one (#3537).
// NEXT_MAJOR(cli): remove `rho daemon serve --http` and `rho mcp serve --http`; the daemon's own listeners replace them.

use std::path::PathBuf;

use rho_daemon::{
    app::{
        daemon_http::{setup::bridge_service, setup_service::Installed},
        http_upgrade::serve_options,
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
}

/// Says that this process, which is `server`, is deprecated, and what to run.
pub(super) fn note_deprecated(server: Server) {
    let (command, what, this) = match server {
        Server::Bridge => ("rho daemon serve --http", "the bridge", "bridge"),
        Server::Mcp => ("rho mcp serve --http", "MCP", "server"),
    };
    let instead = match server {
        Server::Bridge if rho_runs_the_bridge().is_some() => {
            "Run `rho daemon service on` to switch".to_owned()
        }
        Server::Bridge | Server::Mcp => format!(
            "Stop this {this}, then run `{} {}`",
            server.setup(),
            serve_options()
        ),
    };
    eprintln!("`{command}` is deprecated and will be removed in Rho 4.0; the daemon now serves {what} directly. {instead}. See {MORE}");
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
    let stop = match service.manager {
        ServiceManager::Systemd => format!("systemctl --user disable --now {unit}"),
        ServiceManager::Launchd => format!("launchctl bootout gui/$(id -u)/{unit}"),
        ServiceManager::TaskScheduler => format!("schtasks /delete /tn {TASK_FOLDER}{unit} /f"),
    };
    let (remove, setup) = (format!("{stop}; rm '{file}'"), server.setup());
    let options = service
        .read()
        .ok()
        .and_then(|text| options_in(service.manager, &text));
    let then = match options {
        Some(options) => format!("Remove it with `{remove}`, then run `{setup} {options}`."),
        None => format!("Note the options in {file}, remove the service with `{remove}`, then run `{setup}` with those options."),
    };
    format!("{unit} runs {what} as a separate process, which stops working in Rho 4.0. {then}")
}

/// The options `text`, a service a person saved, gives `serve`, for a shell;
/// `None` where it runs something else, such as a script.
fn options_in(manager: ServiceManager, text: &str) -> Option<String> {
    match manager {
        // systemd quotes as a shell does.
        ServiceManager::Systemd => {
            let text = text.replace("\\\n", " ");
            let mut lines = text.lines();
            let start = lines.find(|line| line.starts_with("ExecStart="))?;
            Some(start.split_once(" serve ")?.1.trim().to_owned())
        }
        ServiceManager::Launchd => {
            let (_, options) = text.split_once("<string>serve</string>")?;
            let (options, _) = options.split_once("</array>")?;
            let options = options.split("<string>").skip(1);
            let options = options.filter_map(|option| option.split_once("</string>"));
            let options: Vec<_> = options
                .map(|(option, _)| shell_quote(&xml_unescape(option)))
                .collect();
            Some(options.join(" "))
        }
        ServiceManager::TaskScheduler => None,
    }
}

#[cfg(test)]
#[path = "separate_servers_tests.rs"]
mod tests;
