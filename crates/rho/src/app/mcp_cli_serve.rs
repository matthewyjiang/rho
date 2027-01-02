//! `rho mcp serve` and `rho mcp token`: the boundary that reads the process
//! environment (the caller context it started in, the environment sessions
//! run with, the host name the server goes by, the rho home its record for
//! the daemon uses) and the credential store, then hands resolved values to
//! `rho_daemon::app::mcp_server`.

use rho_protocol::ClientEnvironment;

use crate::app::removed_servers;
use crate::cli::{Cli, McpLimits, McpServeArgs, McpTokenCommand, McpTokenScope};
use rho_daemon::app::mcp_server::{
    self, token_store,
    tokens::{MachineArgument, Rotation, TokenSet},
    watch, DaemonControl, Settings,
};
use rho_other_agents::grant_limits::Workspaces;
use rho_sessions::{
    app::config_repository::ConfigRepository,
    caller_context::{Access, CallerContext},
    credential_store::UntrackedCredentialStore,
};

pub(in crate::app) async fn serve(args: &McpServeArgs, cli: &Cli) -> anyhow::Result<()> {
    if !args.http.is_empty() {
        return Err(removed_servers::mcp_serve_http());
    }
    let dir = rho_other_agents::paths::state_path(&rho_other_agents::paths::rho_dir()?, watch::DIR);
    let terms = settings(&args.limits)?.resolve(cli.config.clone());
    let context = CallerContext::from_env(|name| std::env::var_os(name))?;
    let access = args.scope.map_or(Access::Write, access);
    let environment = ClientEnvironment::of_this_process();
    mcp_server::serve_stdio(
        DaemonControl::new(),
        access,
        context,
        environment,
        terms,
        &dir,
    )
    .await
}

/// What `args` set a server to, `max_watches` aside.
pub(super) fn settings(args: &McpLimits) -> anyhow::Result<Settings> {
    let unnamed = args
        .name
        .as_ref()
        .is_some_and(|name| name.trim().is_empty());
    anyhow::ensure!(!unnamed, "--name must not be empty");
    Ok(Settings {
        name: args.name.clone(),
        max_sessions: args.max_sessions,
        max_depth: args.max_depth,
        max_watches: None,
    })
}

pub(in crate::app) fn token(command: &McpTokenCommand, cli: &Cli) -> anyhow::Result<()> {
    open_credential_store(cli)?;
    match command {
        McpTokenCommand::Rotate {
            name,
            scope,
            workspace,
            machine,
            no_machine,
        } => {
            let machines = match (machine.as_slice(), no_machine) {
                ([], false) => None,
                (machines, _) => Some(
                    machines
                        .iter()
                        .map(|argument| argument.parse::<MachineArgument>())
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|error| anyhow::anyhow!("--machine {error}"))?,
                ),
            };
            let secret = token_store::update(|tokens: &mut TokenSet| {
                tokens.rotate(
                    name,
                    Rotation {
                        access: scope.map(access),
                        workspaces: workspace.clone(),
                        machines,
                    },
                )
            })?;
            // The secret alone on stdout, so a script can capture it.
            println!("{secret}");
            eprintln!(
                    "saved token {name:?}; this is the only time its secret is shown. Send it as `Authorization: Bearer <secret>`."
                );
        }
        McpTokenCommand::List { json } => {
            let tokens = TokenSet::load(&UntrackedCredentialStore)?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&token_list(&tokens))?);
            } else if tokens.tokens.is_empty() {
                println!("no MCP server tokens; create one with `rho mcp token rotate`");
            } else {
                for token in &tokens.tokens {
                    let workspaces: Vec<String> = token
                        .workspaces
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect();
                    println!(
                        "{}  {}  {}",
                        token.name,
                        token.access.name(),
                        workspaces.join(", ")
                    );
                    for (machine, folders) in &token.machines {
                        println!("  also on {machine}: {}", folders_shown(folders));
                    }
                }
            }
        }
        McpTokenCommand::Revoke { name } => {
            token_store::update(|tokens: &mut TokenSet| {
                if !tokens.revoke(name) {
                    anyhow::bail!("no MCP server token named {name:?}");
                }
                Ok(())
            })?;
            // What the daemon shows of the token goes with it, so a new
            // token of that name starts with no client.
            let forgotten = rho_other_agents::paths::rho_dir().and_then(|home| {
                mcp_server::forget_token_uses(
                    &rho_other_agents::paths::state_path(&home, watch::DIR),
                    name,
                )
            });
            if let Err(error) = forgotten {
                tracing::warn!(error = %format!("{error:#}"), "could not forget the revoked token's last use");
            }
            println!("revoked token {name:?}");
        }
    }
    Ok(())
}

/// The folders a token reaches on another machine, as `list` shows them.
fn folders_shown(folders: &Workspaces) -> String {
    match folders {
        Workspaces::Any => "any folder".to_owned(),
        Workspaces::Only(folders) => folders
            .iter()
            .map(|folder| folder.display().to_string())
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn access(scope: McpTokenScope) -> Access {
    match scope {
        McpTokenScope::Read => Access::Read,
        McpTokenScope::Write => Access::Write,
    }
}

/// `rho mcp token list --json`: every token without its hash.
fn token_list(tokens: &TokenSet) -> serde_json::Value {
    serde_json::Value::Array(
        tokens
            .tokens
            .iter()
            .map(|token| {
                serde_json::json!({
                    "name": token.name,
                    "scope": token.access,
                    "workspaces": token.workspaces,
                    "machines": token.machines,
                })
            })
            .collect(),
    )
}

/// Opens the credential store the selected config chooses, as every rho
/// process does before it reads a secret.
pub(super) fn open_credential_store(cli: &Cli) -> anyhow::Result<()> {
    ConfigRepository::new(cli.config.clone())
        .open_credential_store()
        .map(drop)
}
