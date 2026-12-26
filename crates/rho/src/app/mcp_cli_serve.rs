//! `rho mcp serve` and `rho mcp token`: the boundary that reads the process
//! environment (the caller context it started in, the environment sessions
//! run with, the host name the server goes by, the rho home its record for
//! the daemon and an HTTP server's watches use, the executable and arguments it upgrades with,
//! the socket a server it replaced handed it) and the credential store, then hands resolved
//! values to `app::mcp_server`.

use rho_protocol::ClientEnvironment;

use super::{listen, remote};
use crate::{
    app::{
        config_repository::ConfigRepository,
        http_upgrade::{take_over, Upgrade},
        mcp_server::{
            self,
            tokens::{MachineArgument, Rotation, TokenSet},
            watch, DaemonControl, HttpOptions, Settings,
        },
        shutdown_signal::ShutdownSignals,
        token_stores::TokenStores,
    },
    caller_context::{Access, CallerContext, Workspaces},
    cli::{Cli, McpServeArgs, McpTokenCommand, McpTokenScope},
    daemon::{DaemonPaths, Executable},
};

pub(in crate::app) async fn serve(args: &McpServeArgs, cli: &Cli) -> anyhow::Result<()> {
    // Taken first, before anything this process starts could inherit it.
    let inherited_listener = take_over(args.listener_fd, args.predecessor).await?;
    let environment = ClientEnvironment::of_this_process();
    let dir = crate::paths::rho_dir()?.join(watch::DIR);
    if args
        .name
        .as_ref()
        .is_some_and(|name| name.trim().is_empty())
    {
        anyhow::bail!("--name must not be empty");
    }
    let mut settings = Settings {
        name: args.name.clone(),
        max_sessions: args.max_sessions,
        max_depth: args.max_depth,
        max_watches: args.max_watches,
    };
    let terms = settings.clone().resolve(cli.config.clone());
    if cli.config.is_some() {
        // Another server would read the user's config.
        settings.max_depth = Some(terms.limits.max_depth);
    }
    match args.http {
        None => {
            let context = CallerContext::from_env(|name| std::env::var_os(name))?;
            let access = args.scope.map_or(Access::Write, access);
            // The remotes live in the credential store. A host whose store
            // cannot open still drives this machine's sessions.
            match open_credential_store(cli) {
                Ok(()) => remote::note_if_configured().await,
                Err(error) => {
                    tracing::warn!(error = %format!("{error:#}"), "could not open the credential store; serving this machine only");
                }
            }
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
        Some(address) => {
            // The tokens, webhooks, and remotes live in the credential store.
            let credential_store =
                ConfigRepository::new(cli.config.clone()).open_credential_store()?;
            remote::note_if_configured().await;
            let mut signals = ShutdownSignals::install()?;
            mcp_server::serve_http(
                DaemonControl::for_http(),
                HttpOptions {
                    address,
                    allowed_hosts: args.allow_host.clone(),
                    allowed_origins: args.allow_origin.clone(),
                    credential_store,
                    terms,
                    settings,
                    state_dir: DaemonPaths::of_this_process()?.state_dir,
                    dir,
                    inherited_listener,
                    upgrade: upgrade(),
                },
                environment,
                async move {
                    match signals.recv().await {
                        Ok(signal) => eprintln!("rho mcp serve: stopping on {signal}"),
                        Err(error) => eprintln!(
                            "rho mcp serve: stopping; could not wait for a signal: {error}"
                        ),
                    }
                },
            )
            .await
        }
    }
}

/// How this server upgrades in place: its executable, re-executed with the
/// arguments it started with. None where it cannot.
fn upgrade() -> Option<Upgrade> {
    let executable = Executable::of_this_process()
        .inspect_err(|error| {
            tracing::warn!(%error, "could not find the server's executable; it will not upgrade in place");
        })
        .ok()?;
    Some(Upgrade::new(
        "rho mcp serve",
        executable,
        std::env::args_os().skip(1),
    ))
}

pub(in crate::app) async fn token(command: &McpTokenCommand, cli: &Cli) -> anyhow::Result<()> {
    let stores = token_stores(cli)?;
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
            let (secret, elsewhere) = stores.rotate(name, |tokens: &mut TokenSet| {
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
            let mut left_behind = Ok(());
            let take_over = || {
                left_behind = token_stores(cli)?.take_over(name, &stores)?;
                Ok(())
            };
            listen::serve_clients(take_over).await;
            elsewhere.and(left_behind)?;
        }
        McpTokenCommand::List { json } => {
            let tokens = TokenSet::load(&*stores.store()?)?;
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
            if !stores.remove(|tokens: &mut TokenSet| tokens.revoke(name))? {
                anyhow::bail!("no MCP server token named {name:?}");
            }
            // What the daemon shows of the token goes with it, so a new
            // token of that name starts with no client.
            let forgotten = crate::paths::rho_dir()
                .and_then(|home| mcp_server::forget_token_uses(&home.join(watch::DIR), name));
            if let Err(error) = forgotten {
                tracing::warn!(error = %format!("{error:#}"), "could not forget the revoked token's last use");
            }
            println!("revoked token {name:?}");
        }
    }
    Ok(())
}

/// The stores an MCP server's tokens, webhooks and remotes are in.
pub(super) fn token_stores(cli: &Cli) -> anyhow::Result<TokenStores> {
    TokenStores::of_mcp(ConfigRepository::new(cli.config.clone()).open_credential_store()?)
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
