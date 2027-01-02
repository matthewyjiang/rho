//! CLI arguments for `rho mcp`.

use std::path::PathBuf;

use clap::{Subcommand, ValueEnum};

#[derive(Subcommand, Clone, Debug)]
pub enum McpCommand {
    /// List configured MCP servers from the selected config and plugins.
    List {
        /// Print one JSON document instead of text rows.
        #[arg(long)]
        json: bool,
        /// Start enabled servers and report live connection status.
        #[arg(long)]
        connect: bool,
    },
    /// Show one MCP server by identity.
    Show {
        /// Server table key from `[mcp.servers.<id>]`.
        #[arg(value_name = "ID")]
        id: String,
        /// Print one JSON document instead of text.
        #[arg(long)]
        json: bool,
        /// Start enabled servers and report live connection status.
        #[arg(long)]
        connect: bool,
    },
    /// Serve the rho daemon's sessions as an MCP server: list, read, start,
    /// prompt, steer, cancel, and wait for them, and answer their questions.
    ///
    /// Over stdio by default, for a host that starts it as a command. With
    /// `--http`, over streamable HTTP on a loopback or private network
    /// address, for hosts that reach MCP servers by URL; every request then
    /// needs a bearer token from `rho mcp token rotate`, and the server can
    /// POST watched sessions' news to webhooks from `rho mcp webhook add`.
    /// `--http` is deprecated; use `rho mcp setup` instead.
    /// Every tool reaches the machines linked with this one (`rho machines
    /// link`) too: `new` and `list` name one with `machine`, and the other
    /// tools a session as `<machine>:<id>`. Remotes from `rho mcp remote
    /// add`, which add `server` to every tool, still work but are
    /// deprecated. No tool answers a session's approvals or plan
    /// approvals: those wait for a person.
    Serve(McpServeArgs),
    /// Have the daemon serve MCP over HTTP itself from now on, with the
    /// options of `rho mcp serve`, and keep it running (`rho daemon service
    /// on`). An option you leave out goes back to its default.
    #[command(mut_arg("http", |http| http.required(true)))]
    #[command(mut_arg("scope", |scope| scope.hide(true)))]
    Setup(McpServeArgs),
    /// Stop the daemon from serving MCP. Tokens and webhooks stay.
    Remove,
    /// Manage the bearer tokens `rho mcp serve --http` accepts.
    Token {
        #[command(subcommand)]
        command: McpTokenCommand,
    },
    /// Manage the webhooks `rho mcp serve --http` POSTs watched sessions'
    /// news to.
    Webhook {
        #[command(subcommand)]
        command: McpWebhookCommand,
    },
    // NEXT_MAJOR(cli): remove rho mcp remote and the server argument; the mesh replaces them.
    /// Deprecated: link the machines instead (`rho machines link`). Manage
    /// the other machines' `rho mcp serve --http` that this machine's `rho
    /// mcp serve` drives as a hub.
    Remote {
        #[command(subcommand)]
        command: McpRemoteCommand,
    },
    /// Store or delete the secrets MCP servers read through
    /// `env_from_secret` and `headers_from_secret`, kept in the rho
    /// daemon's credential store.
    Secret {
        #[command(subcommand)]
        command: McpSecretCommand,
    },
}

#[derive(Subcommand, Clone, Debug)]
pub enum McpSecretCommand {
    /// Store secret NAME of server ID, replacing any. The value is read
    /// hidden from the terminal, or from standard input when it is not one.
    /// Sessions' servers read it when they next connect.
    Set {
        /// Server table key from `[mcp.servers.<id>]`.
        #[arg(value_name = "ID")]
        id: String,
        /// The secret's name, as `env_from_secret` or
        /// `headers_from_secret` lists it.
        #[arg(value_name = "NAME")]
        name: String,
    },
    /// Delete secret NAME of server ID.
    #[command(visible_alias = "rm")]
    Delete {
        #[arg(value_name = "ID")]
        id: String,
        #[arg(value_name = "NAME")]
        name: String,
    },
}

#[derive(clap::Args, Clone, Debug)]
pub struct McpServeArgs {
    /// Serve streamable HTTP on this address instead of stdio: a loopback
    /// one, such as 127.0.0.1:8765, or this machine's address on a private
    /// network, such as a NetBird or Tailscale peer's 100.x.y.z:8765, where
    /// requests travel as plain HTTP.
    #[arg(long, value_name = "ADDR")]
    pub http: Option<std::net::SocketAddr>,
    /// With `--http`, also accept this `Host` header, such as the tunnel's
    /// public hostname. May be repeated.
    #[arg(long, value_name = "HOST", requires = "http")]
    pub allow_host: Vec<String>,
    /// With `--http`, accept requests from this browser origin, such as
    /// https://app.example.com. Any other `Origin` is refused. May be
    /// repeated.
    #[arg(long, value_name = "ORIGIN", requires = "http")]
    pub allow_origin: Vec<String>,
    /// The deepest a session this server starts may run: 1 for a session
    /// started by a person's or an outside agent's call, one more for each
    /// session in between. Defaults to `behavior.max_session_depth`, 10
    /// unless the config sets it.
    #[arg(long, value_name = "N")]
    pub max_depth: Option<u32>,
    /// How many sessions each caller (each token, over HTTP) may have
    /// running at once. Defaults to 10.
    #[arg(long, value_name = "N")]
    pub max_sessions: Option<u32>,
    /// Over stdio, what the host may do: `read` lists, reads, and waits
    /// for sessions and refuses every other tool; `write`, the default,
    /// also starts, prompts, steers, and cancels them. With `--http` each
    /// token carries its own scope instead.
    #[arg(long, value_enum, conflicts_with = "http")]
    pub scope: Option<McpTokenScope>,
    /// The name this machine goes by: what webhook news says it is from,
    /// and what `server` names it when the server has remotes, which are
    /// deprecated. Defaults to the host name.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// With `--http`, how many sessions each token may watch at once,
    /// stalled watches included. Defaults to 5 times --max-sessions (50
    /// by default). `rho mcp webhook list` shows each token's count.
    #[arg(long, value_name = "N", requires = "http")]
    pub max_watches: Option<u32>,
    /// Internal: the listening socket a server that upgraded in place
    /// handed this one.
    #[arg(long, value_name = "FD", requires = "http", hide = true)]
    pub listener_fd: Option<i32>,
    /// Internal: on Windows, the server that upgraded in place to this one,
    /// whose exit this one waits for before it listens.
    #[arg(long, value_name = "PID", requires = "http", hide = true)]
    pub predecessor: Option<u32>,
}

#[derive(Subcommand, Clone, Debug)]
pub enum McpTokenCommand {
    /// Create token NAME, or give it a new secret, and print the secret
    /// once. The old secret stops working at once.
    Rotate {
        /// The token's name, which refusals and `list` show.
        #[arg(value_name = "NAME")]
        name: String,
        /// What the token may do: `read` lists, reads, and waits for
        /// sessions; `write` also starts, prompts, steers, and cancels
        /// them. A new token defaults to `read`; rotating keeps the
        /// token's scope unless given.
        #[arg(long, value_enum)]
        scope: Option<McpTokenScope>,
        /// A directory whose sessions, and those of everything under it,
        /// the token may reach. May be repeated; a new token needs at least
        /// one, and rotating keeps the token's list unless given.
        #[arg(long, value_name = "DIR")]
        workspace: Vec<PathBuf>,
        /// A machine linked with this one whose sessions the token may
        /// reach through this server, and a folder on that machine, as
        /// `NAME:PATH`, whose sessions alone it may reach there. NAME is
        /// the machine's name as `rho machines list` shows it, which
        /// follows whichever machine is linked under that name, or its
        /// daemon id as `rho machines show` shows it, which pins the token
        /// to that one machine. May be repeated. A token reaches no other
        /// machine unless given; rotating keeps the token's list unless
        /// given.
        #[arg(long, value_name = "NAME[:PATH]")]
        machine: Vec<String>,
        /// Reach no other machine: drop every `--machine` the token had.
        #[arg(long, conflicts_with = "machine")]
        no_machine: bool,
    },
    /// List the tokens: their names, scopes, workspaces, and the other
    /// machines they reach.
    List {
        /// Print one JSON document instead of text rows.
        #[arg(long)]
        json: bool,
    },
    /// Delete token NAME; requests with it are refused at once.
    Revoke {
        #[arg(value_name = "NAME")]
        name: String,
    },
}

#[derive(Subcommand, Clone, Debug)]
pub enum McpWebhookCommand {
    /// Create webhook NAME, or replace it, reading its bearer secret from
    /// stdin: `printf %s "$KEY" | rho mcp webhook add NAME --url URL
    /// --token TOKEN`.
    Add {
        /// The webhook's name, which `watch` and `notify` take.
        #[arg(value_name = "NAME")]
        name: String,
        /// Where to POST: an https URL, or http to a loopback host.
        #[arg(long, value_name = "URL")]
        url: String,
        /// A token whose watches may use the webhook. May be repeated; at
        /// least one.
        #[arg(long, value_name = "TOKEN", required = true)]
        token: Vec<String>,
    },
    /// List the webhooks: their names, URLs, tokens, last delivery, and
    /// stalled watches. Never their secrets.
    List {
        /// Print one JSON document instead of text rows.
        #[arg(long)]
        json: bool,
    },
    /// Delete webhook NAME; watches that use it are dropped before their
    /// next POST.
    Remove {
        #[arg(value_name = "NAME")]
        name: String,
    },
}

#[derive(Subcommand, Clone, Debug)]
pub enum McpRemoteCommand {
    /// Add remote NAME, or replace it, reading the secret of the token it
    /// issued this machine from stdin, and check that it answers:
    /// `ssh NAME '~/.local/bin/rho mcp token rotate hub --scope write
    /// --workspace DIR' | rho mcp remote add NAME --url URL`, with the full
    /// path of `rho` on NAME, which a non-interactive SSH shell may not
    /// have on its PATH.
    Add {
        /// The remote's name, which `server` takes and webhook news names.
        #[arg(value_name = "NAME")]
        name: String,
        /// The remote's MCP endpoint, such as
        /// http://100.92.10.4:8765/mcp: https, or http to a loopback or
        /// private network address.
        #[arg(long, value_name = "URL")]
        url: String,
    },
    /// List the remotes: their names and URLs. Never their secrets.
    List {
        /// Print one JSON document instead of text rows.
        #[arg(long)]
        json: bool,
    },
    /// Delete remote NAME; watches of its sessions are dropped before
    /// their next POST.
    Remove {
        #[arg(value_name = "NAME")]
        name: String,
    },
}

/// What a caller of the MCP server may do: an HTTP token, or the host of a
/// stdio server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum McpTokenScope {
    Read,
    Write,
}
