//! Deterministic ACP peer shared by Channel tests and the debug-only
//! `rho __acp-fixture-agent` subcommand. Blocking client requests run in
//! spawned foreground-independent tasks; callbacks never await an outgoing
//! request on the dispatch loop.

use agent_client_protocol::{
    schema::ProtocolVersion,
    v1::schema::{
        AgentCapabilities, AuthenticateRequest, AuthenticateResponse, AvailableCommand,
        AvailableCommandsUpdate, CancelNotification, InitializeRequest, InitializeResponse,
        LoadSessionRequest, McpCapabilities, NewSessionRequest, NewSessionResponse,
        PermissionOption, PromptCapabilities, PromptRequest, PromptResponse,
        RequestPermissionRequest, ResumeSessionRequest, ResumeSessionResponse,
        SessionAdditionalDirectoriesCapabilities, SessionCapabilities, SessionConfigOption,
        SessionMode, SessionModeState, SessionNotification, SessionResumeCapabilities,
        SessionUpdate, SetSessionConfigOptionRequest, SetSessionConfigOptionResponse,
        SetSessionModeRequest, SetSessionModeResponse, StopReason, ToolCallUpdate,
    },
    v1::{ConnectionTo, Responder},
    Agent, Client, ConnectTo, Error, Handled, UntypedMessage,
};
use rho_tools::cancellation::RunCancellation;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    fs::File,
    io::Write,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tokio::sync::{mpsc, Notify};

mod kiro;
mod load;
mod stdio_mcp;
mod v2;
pub(crate) use kiro::KiroScript;
pub(crate) use load::LoadScript;
use stdio_mcp::SharedStdio;
#[cfg(test)]
pub(crate) use stdio_mcp::StdioMcp;
pub(crate) use stdio_mcp::StdioMcpScript;
pub(crate) use v2::V2Script;
#[cfg(test)]
pub(crate) use v2::V2Step;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Script {
    #[serde(default)]
    pub(crate) initialize_error: Option<String>,
    #[serde(default)]
    pub(crate) authenticate_error: Option<String>,
    #[serde(default)]
    pub(crate) new_session_error: Option<String>,
    #[serde(default)]
    pub(crate) set_mode_error: Option<String>,
    #[serde(default)]
    pub(crate) modes: Vec<String>,
    /// Advertised by `session/new`, and echoed by `session/set_config_option`
    /// unless `config_options_after_set` is nonempty.
    #[serde(default)]
    pub(crate) config_options: Vec<SessionConfigOption>,
    /// The full option set `session/set_config_option` answers with, for
    /// agents where one change moves other options.
    #[serde(default)]
    pub(crate) config_options_after_set: Vec<SessionConfigOption>,
    /// Advertise `_session/steering` in `initialize`.
    #[serde(default)]
    pub(crate) steering: bool,
    /// The `_session/steering` reply: `injected` when unset. Ignored when
    /// `steer_error` is set.
    #[serde(default)]
    pub(crate) steer_reply: Option<Value>,
    #[serde(default)]
    pub(crate) steer_error: Option<String>,
    /// Take a `session/prompt` sent while a turn plays into that turn, as
    /// agy does: the prompt before it is answered `end_turn` at once, and
    /// the turn's end answers this one. With `steer_error` the new prompt
    /// alone is refused.
    #[serde(default)]
    pub(crate) prompt_steers: bool,
    /// With [`Self::prompt_steers`], answer the earlier prompt only as
    /// `session/cancel` comes, before the turn stops: a client that cancels
    /// before it read that answer hears the same.
    #[serde(default)]
    pub(crate) late_handoff: bool,
    /// With [`Self::prompt_steers`] and [`Self::steer_error`], refuse the
    /// new prompt only once the client read the earlier one's `end_turn`,
    /// after these updates. The turn that waited for the steer is over.
    #[serde(default)]
    pub(crate) refuses_late_after: Option<Vec<SessionUpdate>>,
    /// Refuse this method (`session/new`, `session/resume` or
    /// `session/prompt`) with ACP's "Authentication required", on either
    /// protocol version, as a signed-out agent does.
    #[serde(default)]
    pub(crate) wants_sign_in_at: Option<String>,
    /// Name these slash commands before `session/new` is answered, as local
    /// Devin does.
    #[serde(default)]
    pub(crate) commands: Vec<AvailableCommand>,
    pub(crate) turns: Vec<Vec<Step>>,
    /// Advertise `sessionCapabilities.resume`, and play these turns, instead
    /// of `turns`, in a process that resumed its session.
    #[serde(default)]
    pub(crate) resumed_turns: Option<Vec<Vec<Step>>>,
    /// Advertise the top-level `loadSession`, and answer `session/load` as
    /// this says.
    #[serde(default)]
    pub(crate) load: Option<LoadScript>,
    /// Advertise `mcpCapabilities.acp`: take MCP servers carried over the
    /// connection, as claude-agent-acp does.
    #[serde(default)]
    pub(crate) mcp_over_acp: bool,
    /// Advertise `promptCapabilities.image`: take image blocks in
    /// `session/prompt`, as `claude-agent-acp` and `agy` do.
    #[serde(default)]
    pub(crate) image_prompts: bool,
    /// Advertise `sessionCapabilities.additionalDirectories`, as
    /// claude-agent-acp does.
    #[serde(default)]
    pub(crate) added_dirs: bool,
    /// `mcp/message` envelopes sent, in order, before `session/new` is
    /// answered, as claude-agent-acp discovers and lists a server while it
    /// sets the session up; `"$server"` as in [`Step::Mcp`].
    #[serde(default)]
    pub(crate) setup_mcp: Vec<Value>,
    /// A file, relative to the agent's working directory, that marks a
    /// process that stalled on `session/resume`: the first process to
    /// resume its session, finding no such file, makes it and never
    /// answers, as an agent that hangs before it takes its prompt does,
    /// until Rho ends it (within the setup step's budget); later processes
    /// resume as usual.
    #[serde(default)]
    pub(crate) stall_resume_once: Option<String>,
    /// A file, relative to the agent's working directory, that marks a
    /// process whose `session/resume` was refused: the first process to
    /// resume its session, finding no such file, makes it and answers with
    /// an error, as an agent that cannot restore the conversation does;
    /// later processes resume as usual.
    #[serde(default)]
    pub(crate) refuse_resume_once: Option<String>,
    /// Start the stdio MCP server the session's setup request
    /// declared, and speak MCP to it over its stdio, as agy does with rho's
    /// stdio bridge.
    #[serde(default)]
    pub(crate) stdio_mcp: Option<StdioMcpScript>,
    /// Speak ACP v2 only, as this script says, instead of v1: everything
    /// above is the v1 dialect's.
    #[serde(default)]
    pub(crate) v2: Option<V2Script>,
    /// Answer as `kiro-cli acp` does, as this script says, instead of the
    /// generic v1 agent above, whose `turns` it plays.
    #[serde(default)]
    pub(crate) kiro: Option<KiroScript>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub(crate) enum Step {
    Update {
        #[serde(deserialize_with = "update_from_value")]
        update: Box<SessionUpdate>,
    },
    Permission {
        call: Box<ToolCallUpdate>,
        options: Vec<PermissionOption>,
    },
    Extension {
        method: String,
        params: Value,
    },
    /// An `mcp/message` request, as the agent's MCP client sends one to a
    /// server the client declared over ACP: `envelope` is its params, with
    /// `"$server"` standing for the id of the `acp` server the session's
    /// setup declared, `"$session"` for the session's id, `"$cwd"` for the
    /// agent's working directory, and `"$reply:<pointer>"` for what the
    /// JSON pointer finds in the JSON that opens the text of the last
    /// `mcp/message` reply, as an agent passes on what a tool returned,
    /// such as the id of a session it started.
    Mcp {
        envelope: Value,
    },
    /// A JSON-RPC message to the stdio MCP server the session started
    /// ([`Script::stdio_mcp`]); a request's reply is recorded.
    StdioMcp {
        message: Value,
    },
    Stop {
        reason: StopReason,
    },
    /// Signal readiness, then await a real session/cancel notification.
    Hang,
    /// [`Self::Hang`], in the first process to play it, which makes
    /// `marker`, a file relative to the agent's working directory; nothing
    /// in a process that finds it made, which plays on.
    HangOnce {
        marker: String,
    },
    /// Close the transport while the prompt is still pending.
    Disconnect,
    /// Signal readiness, await session/cancel, then close the transport
    /// instead of answering the prompt.
    DisconnectOnCancel,
    /// Signal readiness, then await a `_session/steering` request, or a
    /// prompt that joins the turn ([`Script::prompt_steers`]).
    AwaitSteer,
    /// Send an update before the turn is queued, as claude-agent-acp does
    /// with an open task plan, then wait for the steer it declines.
    BeforeQueued {
        update: Box<SessionUpdate>,
    },
}

/// Parse an update the way the wire does. Inside the internally tagged
/// [`Step`], serde buffers the nested internally tagged `SessionUpdate`, and
/// the schema's default-on-error fields (such as `usage_update.cost`) then
/// silently drop.
fn update_from_value<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Box<SessionUpdate>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    serde_json::from_value(value).map_err(serde::de::Error::custom)
}

/// Whole wire requests/replies, without assertions embedded in the fake.
#[derive(Debug, Default, Serialize)]
pub struct Record {
    pub(crate) requests: Vec<Value>,
    pub(crate) replies: Vec<Value>,
    /// Each entry is also appended here as one JSON line. The debug fixture
    /// needs this because Rho terminates the agent rather than letting it exit.
    #[serde(skip)]
    journal: Option<File>,
}

impl Record {
    fn push_request(&mut self, request: Value) {
        self.write_journal(&json!({"request": request}));
        self.requests.push(request);
    }

    fn push_reply(&mut self, reply: Value) {
        self.write_journal(&json!({"reply": reply}));
        self.replies.push(reply);
    }

    /// Each session setup request's method and the `mcpServers` it
    /// declared, in order.
    pub(crate) fn declared_servers(&self) -> Vec<(String, Vec<Value>)> {
        self.requests
            .iter()
            .filter_map(|request| {
                let method = request["method"].as_str()?;
                matches!(method, "session/new" | "session/resume" | "session/load").then(|| {
                    let servers = request["params"]["mcpServers"].as_array();
                    (method.to_owned(), servers.cloned().unwrap_or_default())
                })
            })
            .collect()
    }

    /// The id of the `acp` MCP server the last session setup declared.
    fn declared_server(&self) -> String {
        let (_, servers) = self.declared_servers().pop().unwrap_or_default();
        servers
            .iter()
            .find(|server| server["type"] == "acp")
            .and_then(|server| server["serverId"].as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    fn write_journal(&mut self, entry: &Value) {
        if let Some(journal) = self.journal.as_mut() {
            // One append per line: `writeln!` would write a JSON value in
            // pieces, which a reader of the journal can see half done, and
            // which another turn's agent could append between.
            journal
                .write_all(format!("{entry}\n").as_bytes())
                .expect("write scripted agent journal");
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Signal {
    Prompt,
    Waiting,
    Cancel,
}

pub struct ScriptedAgent {
    script: Script,
    record: Arc<Mutex<Record>>,
    signals: mpsc::UnboundedSender<Signal>,
}

impl ScriptedAgent {
    pub fn new(script: Script) -> (Self, Arc<Mutex<Record>>, mpsc::UnboundedReceiver<Signal>) {
        let record = Arc::new(Mutex::new(Record::default()));
        let (signals, receiver) = mpsc::unbounded_channel();
        (
            Self {
                script,
                record: Arc::clone(&record),
                signals,
            },
            record,
            receiver,
        )
    }

    /// Also append every recorded request and reply to `journal` as JSONL.
    #[cfg(debug_assertions)]
    pub fn with_journal(self, journal: File) -> Self {
        self.record.lock().expect("script record").journal = Some(journal);
        self
    }

    pub async fn run(self, transport: impl ConnectTo<Agent> + 'static) -> Result<(), Error> {
        let Self {
            script,
            record,
            signals,
        } = self;
        if let Some(v2) = script.v2 {
            return v2::run(v2, script.wants_sign_in_at, record, signals, transport).await;
        }
        if let Some(kiro) = script.kiro {
            return kiro::run(kiro, script.turns, record, signals, transport).await;
        }
        let closed = RunCancellation::new();
        let cancelled = RunCancellation::new();
        let initialize_record = Arc::clone(&record);
        let initialize_error = script.initialize_error;
        let authenticate_error = script.authenticate_error;
        let authenticate_record = Arc::clone(&record);
        let new_record = Arc::clone(&record);
        let new_error = script.new_session_error;
        let wants_sign_in = Arc::new(WantsSignIn(script.wants_sign_in_at));
        let (new_sign_in, resume_sign_in, prompt_sign_in) = (
            Arc::clone(&wants_sign_in),
            Arc::clone(&wants_sign_in),
            wants_sign_in,
        );
        let setup_mcp = script.setup_mcp;
        let commands = script.commands;
        let modes = script.modes;
        let mode_record = Arc::clone(&record);
        let mode_error = script.set_mode_error;
        let new_config_options = script.config_options.clone();
        let config_options = if script.config_options_after_set.is_empty() {
            script.config_options
        } else {
            script.config_options_after_set
        };
        let config_record = Arc::clone(&record);
        let prompt_record = Arc::clone(&record);
        let turns = Arc::new(Mutex::new(VecDeque::from(script.turns)));
        let resume_turns = Arc::clone(&turns);
        let resume_record = Arc::clone(&record);
        let resumes = script.resumed_turns.is_some();
        let resumed_turns = script.resumed_turns.unwrap_or_default();
        let resume_modes = modes.clone();
        let resume_config_options = new_config_options.clone();
        let stall_resume_once = script.stall_resume_once;
        let refuse_resume_once = script.refuse_resume_once;
        let prompt_closed = closed.clone();
        let prompt_cancelled = cancelled.clone();
        let prompt_signals = signals.clone();
        let steered = Arc::new(Notify::new());
        let prompt_steered = Arc::clone(&steered);
        let declined = Arc::new(Notify::new());
        let prompt_declined = Arc::clone(&declined);
        // Like claude-agent-acp, a turn exists for steering only once it is
        // queued, which the fake marks with the turn's first update; until
        // then a steer is declined with `promptRequired`.
        let turn_live = Arc::new(AtomicBool::new(false));
        let prompt_turn_live = Arc::clone(&turn_live);
        let steer_record = Arc::clone(&record);
        let advertise_steering = script.steering;
        let prompt_steers = script.prompt_steers;
        let prompt_steer_error = script.steer_error.clone();
        let open_prompt = OpenPrompt::default();
        let late_handoff = script.late_handoff;
        let refuses_late_after = script.refuses_late_after;
        let handed_off = OpenPrompt::default();
        let cancelled_handoff = Arc::clone(&handed_off);
        let mcp_over_acp = script.mcp_over_acp;
        let image_prompts = script.image_prompts;
        let added_dirs = script.added_dirs;
        let new_stdio_script = script.stdio_mcp;
        let resume_stdio_script = new_stdio_script.clone();
        let stdio: SharedStdio = Arc::default();
        let new_stdio = Arc::clone(&stdio);
        let resume_stdio = Arc::clone(&stdio);
        let prompt_stdio = Arc::clone(&stdio);
        let loads = script.load.is_some();
        let loader = load::Loader {
            script: script.load,
            record: Arc::clone(&record),
            turns: Arc::clone(&turns),
            modes: modes.clone(),
            config_options: new_config_options.clone(),
            stdio: Arc::clone(&stdio),
            stdio_script: new_stdio_script.clone(),
        };
        let steer_reply = match script.steer_error {
            Some(message) => Err(message),
            None => Ok(script
                .steer_reply
                .unwrap_or_else(|| json!({"outcome": "injected"}))),
        };
        Agent
            .v1()
            .name("rho-scripted-agent")
            .on_receive_request(
                async move |request: InitializeRequest, responder, _cx| {
                    record_request(&initialize_record, "initialize", &request);
                    match &initialize_error {
                        Some(message) => responder.respond_with_error(fake_error(message)),
                        None => responder.respond(
                            InitializeResponse::new(ProtocolVersion::V1)
                                .agent_capabilities(
                                    AgentCapabilities::new()
                                        .load_session(loads)
                                        .session_capabilities(
                                            SessionCapabilities::new()
                                                .resume(
                                                    resumes.then(SessionResumeCapabilities::new),
                                                )
                                                .additional_directories(added_dirs.then(
                                                    SessionAdditionalDirectoriesCapabilities::new,
                                                )),
                                        )
                                        .mcp_capabilities(McpCapabilities::new().acp(mcp_over_acp))
                                        .prompt_capabilities(
                                            PromptCapabilities::new().image(image_prompts),
                                        ),
                                )
                                .meta(
                                    advertise_steering
                                        .then(|| json!({"steering": {"supported": true}}))
                                        .and_then(|meta| meta.as_object().cloned()),
                                ),
                        ),
                    }
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: AuthenticateRequest, responder, _cx| {
                    record_request(&authenticate_record, "authenticate", &request);
                    match &authenticate_error {
                        Some(message) => responder.respond_with_error(fake_error(message)),
                        None => responder.respond(AuthenticateResponse::new()),
                    }
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: NewSessionRequest, responder, cx| {
                    record_request(&new_record, "session/new", &request);
                    if new_sign_in.at("session/new") {
                        return responder.respond_with_error(Error::auth_required());
                    }
                    if let Some(message) = &new_error {
                        return responder.respond_with_error(fake_error(message));
                    }
                    let response = NewSessionResponse::new("scripted-session")
                        .modes(session_modes(&modes))
                        .config_options(
                            (!new_config_options.is_empty()).then(|| new_config_options.clone()),
                        );
                    // Off the dispatch loop, which must stay free to take
                    // Rho's answers.
                    let (record, setup_mcp) = (Arc::clone(&new_record), setup_mcp.clone());
                    let (stdio, stdio_script) = (Arc::clone(&new_stdio), new_stdio_script.clone());
                    let servers = request.mcp_servers.clone();
                    let connection = cx.clone();
                    if !commands.is_empty() {
                        cx.send_notification(SessionNotification::new(
                            "scripted-session",
                            SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(
                                commands.clone(),
                            )),
                        ))?;
                    }
                    cx.spawn(async move {
                        if let Some(script) = stdio_script {
                            stdio_mcp::start(&stdio, &record, &servers, script).await?;
                        }
                        send_mcp(
                            &connection.clone().into_raw(),
                            &record,
                            setup_mcp,
                            "scripted-session",
                        )
                        .await?;
                        responder.respond(response)
                    })
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: ResumeSessionRequest, responder, cx| {
                    record_request(&resume_record, "session/resume", &request);
                    if resume_sign_in.at("session/resume") {
                        return responder.respond_with_error(Error::auth_required());
                    }
                    if refuse_resume_once.as_deref().is_some_and(first_to_mark) {
                        return responder
                            .respond_with_error(fake_error("could not restore the conversation"));
                    }
                    if stall_resume_once.as_deref().is_some_and(first_to_mark) {
                        // Held unanswered, off the dispatch loop, until Rho
                        // ends the process.
                        return cx.spawn(async move {
                            let _unanswered = responder;
                            std::future::pending::<Result<(), Error>>().await
                        });
                    }
                    *resume_turns.lock().expect("script turns") =
                        VecDeque::from(resumed_turns.clone());
                    let response = ResumeSessionResponse::new()
                        .modes(session_modes(&resume_modes))
                        .config_options(
                            (!resume_config_options.is_empty())
                                .then(|| resume_config_options.clone()),
                        );
                    let Some(script) = resume_stdio_script.clone() else {
                        return responder.respond(response);
                    };
                    // As agy starts a resumed session's stdio server too,
                    // off the dispatch loop.
                    let (stdio, record) = (Arc::clone(&resume_stdio), Arc::clone(&resume_record));
                    let servers = request.mcp_servers.clone();
                    cx.spawn(async move {
                        stdio_mcp::start(&stdio, &record, &servers, script).await?;
                        responder.respond(response)
                    })
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: LoadSessionRequest, responder, cx| {
                    loader.answer(request, responder, &cx)
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: SetSessionModeRequest, responder, _cx| {
                    record_request(&mode_record, "session/set_mode", &request);
                    match &mode_error {
                        Some(message) => responder.respond_with_error(fake_error(message)),
                        None => responder.respond(SetSessionModeResponse::new()),
                    }
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: SetSessionConfigOptionRequest, responder, _cx| {
                    record_request(&config_record, "session/set_config_option", &request);
                    responder.respond(SetSessionConfigOptionResponse::new(config_options.clone()))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |request: PromptRequest, responder, cx| {
                    record_request(&prompt_record, "session/prompt", &request);
                    if prompt_sign_in.at("session/prompt") {
                        return responder.respond_with_error(Error::auth_required());
                    }
                    let _ = prompt_signals.send(Signal::Prompt);
                    if prompt_steers {
                        let mut open = open_prompt.lock().expect("open prompt");
                        if let Some(earlier) = open.take() {
                            if let (Some(message), Some(updates)) =
                                (&prompt_steer_error, &refuses_late_after)
                            {
                                earlier.respond(PromptResponse::new(StopReason::EndTurn))?;
                                let (refusal, updates) = (fake_error(message), updates.clone());
                                let session = request.session_id.clone();
                                return cx.clone().spawn(async move {
                                    for update in updates {
                                        cx.send_notification(SessionNotification::new(
                                            session.clone(),
                                            update,
                                        ))?;
                                    }
                                    // Answered once the client read all of
                                    // the session's messages before it.
                                    let ask = UntypedMessage::new(
                                        "fake/ask",
                                        json!({"sessionId": session}),
                                    )?;
                                    cx.send_request(ask).block_task().await?;
                                    responder.respond_with_error(refusal)
                                });
                            }
                            if let Some(message) = &prompt_steer_error {
                                *open = Some(earlier);
                                responder.respond_with_error(fake_error(message))?;
                            } else {
                                *open = Some(responder);
                                if late_handoff {
                                    *handed_off.lock().expect("handed off") = Some(earlier);
                                } else {
                                    earlier.respond(PromptResponse::new(StopReason::EndTurn))?;
                                }
                            }
                            prompt_steered.notify_one();
                            return Ok(());
                        }
                    }
                    let steps = turns
                        .lock()
                        .expect("script turns")
                        .pop_front()
                        .ok_or_else(|| fake_error("unexpected prompt"))?;
                    let record = Arc::clone(&prompt_record);
                    let signals = prompt_signals.clone();
                    let cancelled = prompt_cancelled.clone();
                    let closed = prompt_closed.clone();
                    let steered = Arc::clone(&prompt_steered);
                    let turn_live = Arc::clone(&prompt_turn_live);
                    let declined = Arc::clone(&prompt_declined);
                    let stdio = Arc::clone(&prompt_stdio);
                    let open = Arc::clone(&open_prompt);
                    *open.lock().expect("open prompt") = Some(responder);
                    cx.clone().spawn(async move {
                        play_turn(
                            cx,
                            request,
                            open,
                            steps,
                            TurnControls {
                                record,
                                signals,
                                cancelled,
                                closed,
                                steered,
                                turn_live,
                                declined,
                                stdio,
                            },
                        )
                        .await
                    })
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_notification(
                async move |request: CancelNotification, _cx| {
                    record_request(&record, "session/cancel", &request);
                    let _ = signals.send(Signal::Cancel);
                    let earlier = cancelled_handoff.lock().expect("handed off").take();
                    if let Some(earlier) = earlier {
                        earlier.respond(PromptResponse::new(StopReason::EndTurn))?;
                    }
                    cancelled.cancel();
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: UntypedMessage, responder: Responder<Value>, _cx| {
                    if request.method != "_session/steering" {
                        return Ok(Handled::No {
                            message: (request, responder),
                            retry: false,
                        });
                    }
                    record_request(&steer_record, &request.method, &request.params);
                    if !turn_live.load(Ordering::SeqCst) {
                        responder.respond(
                            json!({"outcome": "promptRequired", "reason": "noRunningTurn"}),
                        )?;
                        declined.notify_one();
                        return Ok(Handled::Yes);
                    }
                    steered.notify_one();
                    match &steer_reply {
                        Ok(reply) => responder.respond(reply.clone())?,
                        Err(message) => responder.respond_with_error(fake_error(message))?,
                    }
                    Ok(Handled::Yes)
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(transport, async move |cx| {
                tokio::select! { _ = cx.incoming_closed() => {}, _ = closed.cancelled() => {} }
                Ok(())
            })
            .await
    }
}

/// Sends `envelopes` as `mcp/message` requests to the server the last
/// session setup declared, in order, recording each reply.
async fn send_mcp(
    cx: &agent_client_protocol::ConnectionTo<Client>,
    record: &Mutex<Record>,
    envelopes: Vec<Value>,
    session: &str,
) -> Result<(), agent_client_protocol::Error> {
    for envelope in envelopes {
        let server = record.lock().expect("script record").declared_server();
        let envelope = substitute(envelope, &server, session, record);
        let response = cx
            .send_request(UntypedMessage::new("mcp/message", envelope)?)
            .block_task()
            .await;
        let reply = match response {
            Ok(result) => json!({"method": "mcp/message", "result": result}),
            Err(error) => json!({"method": "mcp/message", "error": error}),
        };
        record.lock().expect("script record").push_reply(reply);
    }
    Ok(())
}

/// `value` with each placeholder string replaced: `"$server"`,
/// `"$session"`, `"$cwd"`, and `"$reply:<pointer>"`, by what the JSON
/// pointer finds in the JSON that opens the text of the last `mcp/message`
/// reply `record` holds (see [`Step::Mcp`]). A placeholder that resolves to
/// nothing, or any other string that starts with `$`, as a misspelt
/// `"$sesion"` would, is a bug in the script, which panics.
fn substitute(value: Value, server: &str, session: &str, record: &Mutex<Record>) -> Value {
    // Read once, at the first `$reply:` placeholder.
    let returned = std::cell::OnceCell::new();
    replace_strings(value, &|text: &str| match text {
        "$server" => Some(Value::String(server.to_owned())),
        "$session" => Some(Value::String(session.to_owned())),
        "$cwd" => {
            let cwd = std::env::current_dir()
                .expect("the scripted agent's working directory, for the script's `$cwd`");
            Some(Value::String(cwd.display().to_string()))
        }
        _ => {
            let Some(pointer) = text.strip_prefix("$reply:") else {
                assert!(
                    !text.starts_with('$'),
                    "the script's `{text}` is no placeholder: use `$server`, `$session`, \
                     `$cwd`, or `$reply:<pointer>`"
                );
                return None;
            };
            let returned = returned.get_or_init(|| last_returned(record));
            let found = returned
                .as_ref()
                .and_then(|returned| returned.pointer(pointer));
            Some(found.cloned().unwrap_or_else(|| {
                panic!(
                    "the script's `{text}` finds nothing in the JSON the last `mcp/message` \
                     reply returned: {returned:?}"
                )
            }))
        }
    })
}

/// The JSON that opens the text of the last `mcp/message` reply `record`
/// holds, as a tool returns JSON ahead of any note it adds; `None` without
/// one.
fn last_returned(record: &Mutex<Record>) -> Option<Value> {
    let record = record.lock().expect("script record");
    let text = record
        .replies
        .iter()
        .rev()
        .find(|reply| reply["method"] == "mcp/message")
        // The envelope's result, around the MCP call's.
        .and_then(|reply| reply["result"]["result"]["content"][0]["text"].as_str())?;
    let mut values = serde_json::Deserializer::from_str(text).into_iter::<Value>();
    values.next()?.ok()
}

/// `value` with each string `replace` answers for replaced by its answer.
fn replace_strings(value: Value, replace: &impl Fn(&str) -> Option<Value>) -> Value {
    match value {
        Value::String(text) => replace(&text).unwrap_or(Value::String(text)),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| replace_strings(item, replace))
                .collect(),
        ),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, item)| (key, replace_strings(item, replace)))
                .collect(),
        ),
        other => other,
    }
}

/// Whether this process is the first to reach a once-only step marked by
/// `marker`, a file relative to its working directory: it makes the file,
/// so no later process is.
fn first_to_mark(marker: &str) -> bool {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker)
        .is_ok()
}

/// `modes` as a session setup's answer offers them.
fn session_modes(modes: &[String]) -> SessionModeState {
    let offered = modes
        .iter()
        .map(|mode| SessionMode::new(mode.clone(), mode.clone()));
    SessionModeState::new("agent", offered.collect())
}

fn record_request(record: &Mutex<Record>, method: &str, request: &impl Serialize) {
    record
        .lock()
        .expect("script record")
        .push_request(json!({"method": method, "params": request}));
}

/// [`Script::wants_sign_in_at`].
struct WantsSignIn(Option<String>);

impl WantsSignIn {
    fn at(&self, method: &str) -> bool {
        self.0.as_deref() == Some(method)
    }
}

fn fake_error(message: &str) -> Error {
    let mut error = Error::internal_error();
    error.message = message.into();
    error
}

/// The prompt a turn's end answers: the last one the turn took.
type OpenPrompt = Arc<Mutex<Option<Responder<PromptResponse>>>>;

struct TurnControls {
    record: Arc<Mutex<Record>>,
    signals: mpsc::UnboundedSender<Signal>,
    cancelled: RunCancellation,
    closed: RunCancellation,
    steered: Arc<Notify>,
    turn_live: Arc<AtomicBool>,
    declined: Arc<Notify>,
    stdio: SharedStdio,
}

async fn play_turn(
    cx: ConnectionTo<Client>,
    request: PromptRequest,
    open: OpenPrompt,
    steps: Vec<Step>,
    controls: TurnControls,
) -> Result<(), Error> {
    let TurnControls {
        record,
        signals,
        cancelled,
        closed,
        steered,
        turn_live,
        declined,
        stdio,
    } = controls;
    let end = |reason| {
        let prompt = open.lock().expect("open prompt").take();
        let prompt = prompt.expect("a turn has an open prompt");
        prompt.respond(PromptResponse::new(reason))
    };
    for step in steps {
        match step {
            Step::Update { update } => {
                turn_live.store(true, Ordering::SeqCst);
                cx.send_notification(SessionNotification::new(
                    request.session_id.clone(),
                    *update,
                ))?;
            }
            Step::Permission { call, options } => {
                let response = cx
                    .send_request(RequestPermissionRequest::new(
                        request.session_id.clone(),
                        *call,
                        options,
                    ))
                    .block_task()
                    .await?;
                record.lock().expect("script record").push_reply(
                    json!({"method": "session/request_permission", "result": response}),
                );
            }
            Step::Extension { method, params } => {
                let response = cx
                    .send_request(UntypedMessage::new(&method, params)?)
                    .block_task()
                    .await;
                let reply = match response {
                    Ok(result) => json!({"method": method, "result": result}),
                    Err(error) => json!({"method": method, "error": error}),
                };
                record.lock().expect("script record").push_reply(reply);
            }
            Step::Mcp { envelope } => {
                let session = request.session_id.to_string();
                send_mcp(&cx.clone().into_raw(), &record, vec![envelope], &session).await?;
            }
            Step::StdioMcp { message } => stdio_mcp::send(&stdio, &record, vec![message]).await,
            Step::Stop { reason } => {
                turn_live.store(false, Ordering::SeqCst);
                return end(reason);
            }
            Step::Hang => {
                let _ = signals.send(Signal::Waiting);
                cancelled.cancelled().await;
                return end(StopReason::Cancelled);
            }
            Step::HangOnce { marker } => {
                if first_to_mark(&marker) {
                    let _ = signals.send(Signal::Waiting);
                    cancelled.cancelled().await;
                    return end(StopReason::Cancelled);
                }
            }
            Step::Disconnect => {
                closed.cancel();
                return std::future::pending().await;
            }
            Step::DisconnectOnCancel => {
                let _ = signals.send(Signal::Waiting);
                cancelled.cancelled().await;
                closed.cancel();
                return std::future::pending().await;
            }
            Step::BeforeQueued { update } => {
                cx.send_notification(SessionNotification::new(
                    request.session_id.clone(),
                    *update,
                ))?;
                declined.notified().await;
            }
            Step::AwaitSteer => {
                let _ = signals.send(Signal::Waiting);
                steered.notified().await;
            }
        }
    }
    Err(fake_error("script turn has no stop step"))
}
