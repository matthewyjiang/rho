//! `rho mcp serve`: the session-control core (`app::session_control`) as an
//! MCP server, over stdio or streamable HTTP (`http_server.rs`).
//!
//! The server is a thin adapter: each MCP tool is one core action, its
//! input schema the action's params, its result the action's JSON. It adds
//! no policy, and runs no core of its own: it sends every call to the
//! daemon, which runs it through its core (`control.rs`). Over stdio the
//! caller is whoever started the process, with a [`Grant::local`] of the
//! access `--scope` gives; over HTTP each request's bearer token names its
//! grant (`tokens.rs`). The daemon's core enforces both, with the server's
//! limits.
//!
//! Each call's caller context (`rho_sessions::caller_context`) is the one a rho
//! session's MCP client sends in the request's `_meta`, which the server
//! declares it reads. Without one, a stdio call is from the context the
//! process started in, and an HTTP call from an outside agent's: depth 0,
//! whatever the listener's own. The context's scope narrows the grant; over
//! HTTP it can never widen a token's.
//!
//! The server serves every outside action ([`ServedTool::core_actions`]), and an
//! unknown tool name is refused before anything runs. `answer` answers a
//! session's questions, as the caller's grant allows a prompt; no tool
//! answers its approvals or plan approvals, which wait for a person.
//!
//! Over HTTP the server adds webhook watches (`watch/`): `watch` and
//! `unwatch`, and `notify` on `new` and `prompt`, which have it POST a
//! session's news to a target the owner configured (`webhooks.rs`). Every
//! other call still goes to the core unchanged. A server that does not keep
//! the rho home's watches, because another one does, lists none of them.
//!
//! A server with remotes is a hub (`remotes/`): every tool takes `server`,
//! and a call for another machine goes to that machine's server. The hub
//! keeps the watches of remote sessions itself, so remotes need no webhook.
//!
//! The daemon runs the HTTP server itself on the addresses it listens on
//! (`app::daemon_listen`), by the same code (`http_server::HttpMcp`).
//!
//! Every server records itself for its daemon, which reports it through
//! `rho/mcp/get` (`status/`): how its clients reach it while it runs, and
//! over HTTP each token's last use and the client that made it.

use std::sync::Arc;

use rmcp::transport::{async_rw::AsyncRwTransport, common::http_header::HEADER_SESSION_ID};
use rmcp::{
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
        InitializeRequestParams, InitializeResult, ListToolsResult, MetaObject,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
    },
    service::RequestContext,
    ErrorData, RoleServer, ServerHandler,
};

use rho_protocol::ClientEnvironment;

use super::session_control::{OutsideCaller, OutsideGrant};
use rho_sessions::app::session_policy::Limits;
use rho_sessions::caller_context::{Access, CallerContext};
use rho_sessions::session::command::Action;

mod control;
mod http_server;
mod lasts;
pub mod remotes;
mod settings;
pub(super) mod shared_reads;
mod status;
mod stdio;
pub mod token_store;
pub mod tokens;
mod tool;
pub mod watch;
pub mod webhooks;

pub use control::DaemonControl;
pub use http_server::{serve_http, HttpOptions, ENDPOINT};
pub(super) use http_server::{HttpMcp, HttpMcpAddress};
use lasts::Lasts;
use remotes::{Arrival, Asked, Machines, Route, Servers, LASTING};
pub use settings::Settings;
pub(super) use settings::Terms;
pub use status::forget as forget_token_uses;
pub(crate) use status::read as read_status;
pub(super) use status::Registration;
use status::{RecordedTransport, UseRecorder, UsedBy};
use token_store::Accounts;
use tool::ServedTool;
use watch::{WatchMode, Watches};

/// What the server tells a host about itself.
const INSTRUCTIONS: &str = "Start, drive, and follow rho agent sessions through the rho daemon. \
    `new` starts a session in a workspace with a first prompt; `wait` follows it until it \
    settles or needs a person, returning a cursor to call again while `done` is false; `read` \
    pages through a transcript. `answer` answers a question a session waits on, by the `id` in \
    `wait`'s `inputs`. A turn that needs an approval waits for a person in rho: no tool here can \
    answer it.";

/// The MCP handler: every tool call goes to the core for its caller.
#[derive(Clone)]
pub(super) struct SessionTools {
    control: DaemonControl,
    transport: Transport,
    /// This server, by name, and the remotes it reaches.
    servers: Servers,
    /// The environment the sessions a call starts or prompts run with, the
    /// call's context set in it: this process's, or what the listen record
    /// gives its address.
    environment: ClientEnvironment,
    /// What every call is held to ([`Terms::limits`]).
    limits: Limits,
}

/// Where a call's grant, and its caller context when the request sends
/// none, come from.
#[derive(Clone)]
enum Transport {
    /// The local caller's grant for every call, and the context the process
    /// started in.
    Stdio {
        grant: Box<OutsideGrant>,
        context: CallerContext,
    },
    /// The grant the HTTP layer put on the request after it checked the
    /// bearer token, which a request without one lacks and is refused;
    /// whether the server keeps the webhook watches; and where it notes
    /// each token's uses.
    Http {
        watches: WatchMode,
        uses: UseRecorder,
    },
}

impl Transport {
    /// The watches, when this server keeps them and offers their tools.
    fn watches(&self) -> Option<&Watches> {
        match self {
            Self::Http {
                watches: WatchMode::On(watches),
                ..
            } => Some(watches.as_ref()),
            Self::Stdio { .. }
            | Self::Http {
                watches: WatchMode::Off(_),
                ..
            } => None,
        }
    }
}

impl SessionTools {
    /// The call's caller: its transport's grant, narrowed by the context
    /// the request sends or the transport's own.
    fn caller(&self, context: &RequestContext<RoleServer>) -> Result<OutsideCaller, ErrorData> {
        let sent = CallerContext::from_meta(&context.meta)
            .map_err(|error| ErrorData::invalid_params(format!("{error:#}"), None))?;
        let (grant, default) = match &self.transport {
            Transport::Stdio { grant, context } => (OutsideGrant::clone(grant), context.clone()),
            Transport::Http { .. } => {
                let grant = request_grant(context).cloned().ok_or_else(|| {
                    ErrorData::invalid_request("the request carries no token", None)
                })?;
                (grant, CallerContext::ROOT)
            }
        };
        Ok(OutsideCaller::new(
            grant,
            &sent.unwrap_or(default),
            self.environment.clone(),
            self.limits,
        ))
    }

    /// Notes, over HTTP, that the request's token was used now, by
    /// `client`, if it named itself.
    fn note_use(&self, context: &RequestContext<RoleServer>, client: Option<&Implementation>) {
        let Transport::Http { uses, .. } = &self.transport else {
            return;
        };
        if let Some(token) = request_grant(context).and_then(OutsideGrant::token_name) {
            let client = client.map(|client| UsedBy::named(&client.name, &client.version));
            uses.note(token, client);
        }
    }
}

/// The grant the HTTP layer put on the request after it checked the
/// bearer token; `None` over stdio.
fn request_grant(context: &RequestContext<RoleServer>) -> Option<&OutsideGrant> {
    context
        .extensions
        .get::<::http::request::Parts>()
        .and_then(|parts| parts.extensions.get::<OutsideGrant>())
}

/// The MCP client a request after the handshake names: the one its `_meta`
/// names, as a client of MCP 2026-07-28 sends with every request, else,
/// within an MCP session, the one its `initialize` named. rmcp gives a
/// request outside any session a stand-in peer, naming rmcp itself, which
/// is never taken for the client, nor for a 2026-07-28 request, which
/// rmcp serves outside the session even when it names one.
fn request_client(context: &RequestContext<RoleServer>) -> Option<Implementation> {
    let in_session = context.meta.protocol_version().is_none()
        && context
            .extensions
            .get::<::http::request::Parts>()
            .is_some_and(|parts| parts.headers.contains_key(HEADER_SESSION_ID));
    context.meta.client_info().or_else(|| {
        in_session
            .then(|| context.peer.peer_info())
            .flatten()
            .map(|info| info.client_info.clone())
    })
}

impl ServerHandler for SessionTools {
    fn get_info(&self) -> ServerConfig {
        let capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_experimental_with(CallerContext::capability())
            .build();
        let instructions = match self.transport.watches() {
            Some(watches) => format!("{INSTRUCTIONS} {}", watches.instructions()),
            None => INSTRUCTIONS.to_owned(),
        };
        ServerConfig::new(capabilities)
            .with_server_info(Implementation::new("rho", env!("RHO_APP_VERSION")))
            .with_instructions(instructions)
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, ErrorData> {
        context.peer.set_peer_info(request.clone());
        self.note_use(&context, Some(&request.client_info));
        self.negotiate_initialize(&request)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        self.note_use(&context, request_client(&context).as_ref());
        let watching = self.transport.watches().is_some();
        let machines = self.servers.load(Arrival::of(&context.meta)).await;
        let mut tools: Vec<Tool> = ServedTool::core_actions()
            .map(|action| {
                let schema = action.input_schema();
                let schema = if watching {
                    watch::with_notify(action, schema)
                } else {
                    schema
                };
                tool(
                    action,
                    machines.with_server(ServedTool::Core(action), schema),
                )
            })
            .collect();
        if watching {
            tools.extend(watch::watch_tools().map(|(served, mut tool)| {
                let schema = machines.with_server(served, (*tool.input_schema).clone());
                tool.input_schema = Arc::new(schema);
                tool
            }));
        }
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        self.note_use(&context, request_client(&context).as_ref());
        // Refused before anything runs. Stdio serves no watch tools.
        let tool = match &self.transport {
            Transport::Stdio { .. } => ServedTool::core(&request.name),
            Transport::Http { .. } => ServedTool::from_name(&request.name),
        }
        .ok_or_else(|| {
            ErrorData::invalid_params(format!("no tool named {:?}", request.name), None)
        })?;
        let arrival = Arrival::of(&context.meta);
        let caller = match arrival {
            Arrival::Direct => self.caller(&context)?,
            // Served on this machine's sessions, never sent on over a link.
            Arrival::Forwarded(_) => self.caller(&context)?.here_only(),
        };
        let control = match arrival {
            // A hub's watch asks on nobody's call.
            Arrival::Forwarded(Asked::ByWatch) => self.control.running_only(),
            Arrival::Direct | Arrival::Forwarded(Asked::ByCall) => self.control.clone(),
        };
        let machines = self.servers.load(arrival).await;
        let arguments = request.arguments.unwrap_or_default();
        let call = Asker {
            control: &control,
            caller: &caller,
        };
        let result = match self.dispatch(call, &machines, tool, arguments).await {
            Ok(value) => {
                let text = serde_json::to_string_pretty(&value)
                    .map_err(|error| ErrorData::internal_error(error.to_string(), None))?;
                CallToolResult::success(vec![ContentBlock::text(text)])
            }
            // Refusals and failures go to the model, which can act on them,
            // and say whether they last, which a hub's watch reads.
            Err((error, lasts)) => {
                let result = CallToolResult::error(vec![ContentBlock::text(error)]);
                match lasts {
                    Lasts::ForGood => {
                        result.with_meta(Some(MetaObject(serde_json::Map::from_iter([(
                            LASTING.to_owned(),
                            serde_json::Value::Bool(true),
                        )]))))
                    }
                    Lasts::ForNow => result,
                }
            }
        };
        Ok(result.into())
    }
}

impl SessionTools {
    /// Runs `tool` for `call`'s caller on the one of `machines` its
    /// `arguments` name.
    async fn dispatch(
        &self,
        call: Asker<'_>,
        machines: &Machines,
        tool: ServedTool,
        mut arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<serde_json::Value, (String, Lasts)> {
        let target = match machines
            .route(tool, &mut arguments)
            .map_err(|error| (error.to_string(), error.lasts()))?
        {
            Route::Every => return Ok(machines.list_every(call, arguments).await),
            Route::One(target) => target,
        };
        let mut result = match (&self.transport, tool) {
            (Transport::Http { watches, .. }, tool) => watches
                .call(call, tool, arguments, &target)
                .await
                .map_err(|error| (error.to_string(), error.lasts()))?,
            (Transport::Stdio { .. }, ServedTool::Core(action)) => target
                .call(call, action, arguments)
                .await
                .map_err(|error| (error.to_string(), error.lasts()))?,
            // `call_tool` refused these already.
            (Transport::Stdio { .. }, ServedTool::Watch | ServedTool::Unwatch) => {
                return Err((format!("no tool named {:?}", tool.name()), Lasts::ForGood))
            }
        };
        machines.stamp(&mut result, &target, tool);
        Ok(result)
    }
}

/// The MCP tool for `action`, taking `schema`.
fn tool(action: Action, schema: serde_json::Map<String, serde_json::Value>) -> Tool {
    let annotations =
        ToolAnnotations::with_title(action.name()).read_only(action.needs() == Access::Read);
    Tool::new(action.name(), action.description(), schema).with_annotations(annotations)
}

/// Who asks for one call, and how the call reaches the daemon's session
/// control.
#[derive(Clone, Copy)]
pub(crate) struct Asker<'a> {
    pub(crate) control: &'a DaemonControl,
    pub(crate) caller: &'a OutsideCaller,
}

/// This server's id, made once as it starts: its process id, for a reader
/// of the daemon's log, and a random part, so a later process with the
/// same id is another server. A stdio server holds its sessions under it
/// in the daemon, and every server names its record for the daemon by it
/// (`status/`).
fn server_id() -> String {
    let random = uuid::Uuid::new_v4().simple().to_string();
    format!("{}-{}", std::process::id(), &random[..8])
}

/// Serves the tools over stdio until the host closes stdin and its calls
/// have finished, for the process's caller with `access`, in `context`
/// unless a call sends its own, the sessions they start running with
/// `environment`, on `terms`, recorded for the daemon in
/// `dir`, `<rho home>/mcp-serve`, while it runs.
pub async fn serve_stdio(
    control: DaemonControl,
    access: Access,
    context: CallerContext,
    environment: ClientEnvironment,
    terms: Terms,
    dir: &std::path::Path,
) -> anyhow::Result<()> {
    let id = server_id();
    let _registration = status::register(dir, &id, RecordedTransport::Stdio);
    let tools = SessionTools {
        control,
        transport: Transport::Stdio {
            grant: Box::new(OutsideGrant::local(access, id)),
            context,
        },
        servers: Servers::new(terms.name, Accounts::rho()),
        environment,
        limits: terms.limits,
    };
    let (stdin, stdout) = rmcp::transport::stdio();
    stdio::serve(tools, AsyncRwTransport::new_server(stdin, stdout)).await
}
