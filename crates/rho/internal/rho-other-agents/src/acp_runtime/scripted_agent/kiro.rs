//! The fake agent as `kiro-cli acp` answers on its V3 engine
//! ([`super::Script::kiro`]). What it sends, and in which order, follows the
//! shapes other clients recorded (`crates/rho/tests/fixtures/kiro_acp/README.md`).

use std::{
    collections::VecDeque,
    sync::{atomic::AtomicBool, Arc, Mutex},
};

use agent_client_protocol::{
    schema::ProtocolVersion,
    v1::{
        schema::{
            AgentCapabilities, CancelNotification, InitializeRequest, InitializeResponse,
            McpServer, PromptRequest,
        },
        ConnectionTo, Responder,
    },
    Agent, Client, ConnectTo, Error, Handled, UntypedMessage,
};
use rho_tools::cancellation::RunCancellation;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};

use super::{
    play_turn, record_request,
    stdio_mcp::{self, SharedStdio, StdioMcpScript},
    Record, Signal, Step, TurnControls,
};

/// The id of every session the fake opens.
const SESSION: &str = "kiro-session";

/// The agent Kiro runs unasked, and falls back to.
const OWN_AGENT: &str = "vibe";

/// The id of the one message a turn's `_session/steer` queues.
const STEER: &str = "steer-1";

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct KiroScript {
    /// Another agent than the V3 one: its `initialize` names no extension.
    pub(crate) not_v3: bool,
    /// Nobody is signed in: every session is refused for it.
    pub(crate) signed_out: bool,
    /// It refuses every option, with the code it refuses a signed-out
    /// person with.
    pub(crate) refuses_options: bool,
    /// Every session it is asked to load is gone.
    pub(crate) lost_session: bool,
    /// It takes no agent of the client's.
    pub(crate) ignores_agent: bool,
    /// It offers the client's agent, then no longer knows it as the client
    /// selects it, answers success, and runs its own.
    pub(crate) forgets_agent: bool,
    /// The categories of tools it gives the client's agent, whatever its
    /// `tools` say; by them when absent.
    pub(crate) tool_tags: Option<Vec<String>>,
    /// It offers its models only after it answered `session/new`.
    pub(crate) models_late: bool,
    /// What becomes of a message it queues into a turn.
    pub(crate) steers: Steers,
    /// Played, instead of [`super::Script::turns`], in a process that
    /// loaded its session.
    pub(crate) loaded_turns: Vec<Vec<Step>>,
    /// As [`super::Script::stdio_mcp`].
    pub(crate) stdio_mcp: Option<StdioMcpScript>,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Steers {
    #[default]
    Inject,
    /// Out of its queue again at once, in no turn.
    Drop,
    /// Queued until the client clears it.
    Hold,
}

/// What the session is on.
struct Session {
    agent: String,
    model: String,
    effort: Option<String>,
    autopilot: String,
    /// The agents the client sent, by id, each with its `tools`.
    sent: Vec<(String, Vec<String>)>,
}

impl Session {
    fn options(&self, models: bool) -> Value {
        let select = |id: &str, category: Option<&str>, current: &str, values: &[&str]| {
            let values: Vec<_> = values
                .iter()
                .map(|value| json!({"value": value, "name": value}))
                .collect();
            let mut option = json!({
                "id": id, "name": id, "type": "select",
                "currentValue": current, "options": values,
            });
            if let Some(category) = category {
                option["category"] = category.into();
            }
            option
        };
        let agents: Vec<&str> = self.agents().collect();
        let mut options = vec![select("mode", Some("mode"), &self.agent, &agents)];
        if models {
            let offered = ["auto", "claude-sonnet-5"];
            options.push(select("model", Some("model"), &self.model, &offered));
        }
        if let Some(effort) = &self.effort {
            let offered = ["low", "medium", "high"];
            options.push(select(
                "effortLevel",
                Some("thought_level"),
                effort,
                &offered,
            ));
        }
        options.push(select("autopilot", None, &self.autopilot, &["on", "off"]));
        let content = ["enabled", "disabled"];
        options.push(select("contentCollection", None, "disabled", &content));
        options.into()
    }

    fn agents(&self) -> impl Iterator<Item = &str> {
        std::iter::once(OWN_AGENT).chain(self.sent.iter().map(|(id, _)| id.as_str()))
    }

    fn set(&mut self, option: &str, value: &str) {
        match option {
            "mode" => self.agent = value.to_owned(),
            "model" => {
                self.model = value.to_owned();
                self.effort = (value != "auto").then(|| "medium".to_owned());
            }
            "effortLevel" => self.effort = Some(value.to_owned()),
            "autopilot" => self.autopilot = value.to_owned(),
            _ => {}
        }
    }
}

struct Kiro {
    script: KiroScript,
    session: Mutex<Session>,
    record: Arc<Mutex<Record>>,
    turns: Mutex<VecDeque<Vec<Step>>>,
    stdio: SharedStdio,
    /// `_session/steer` came in.
    steered: Arc<Notify>,
}

impl Kiro {
    fn notify(&self, cx: &ConnectionTo<Client>, method: &str, params: Value) -> Result<(), Error> {
        cx.send_notification(UntypedMessage::new(method, params)?)
    }

    fn update(&self, cx: &ConnectionTo<Client>, update: Value) -> Result<(), Error> {
        let params = json!({"sessionId": SESSION, "update": update});
        self.notify(cx, "session/update", params)
    }

    /// One of its `session_info_update`s, `news` under `_meta.kiro`.
    fn news(&self, cx: &ConnectionTo<Client>, news: Value) -> Result<(), Error> {
        let meta = json!({"kiro": news});
        self.update(
            cx,
            json!({"sessionUpdate": "session_info_update", "_meta": meta}),
        )
    }

    fn tell_options(&self, cx: &ConnectionTo<Client>) -> Result<(), Error> {
        let options = self.session.lock().expect("Kiro session").options(true);
        self.update(
            cx,
            json!({"sessionUpdate": "config_option_update", "configOptions": options}),
        )
    }

    /// Tells the categories of tools the session's agent has.
    fn tell_tools(&self, cx: &ConnectionTo<Client>) -> Result<(), Error> {
        let tags: Vec<String> = {
            let session = self.session.lock().expect("Kiro session");
            let all = || {
                ["read", "write", "shell", "web"]
                    .map(str::to_owned)
                    .to_vec()
            };
            let sent = session.sent.iter().find(|(id, _)| *id == session.agent);
            match (sent, &self.script.tool_tags) {
                (None, _) => all(),
                (Some(_), Some(tags)) => tags.clone(),
                (Some((_, tools)), None) if tools.iter().any(|tool| tool == "*") => all(),
                (Some((_, tools)), None) => tools
                    .iter()
                    .filter(|tool| !tool.starts_with('@'))
                    .cloned()
                    .collect(),
            }
        };
        let tags: Vec<_> = tags
            .iter()
            .map(|tag| json!({"source": "builtin", "tag": tag}))
            .collect();
        self.notify(
            cx,
            "_kiro/tools/didChange",
            json!({"sessionId": SESSION, "tags": tags}),
        )
    }

    /// Sets the session up as `session/new` and `session/load` both do, and
    /// answers. It waits on the client's shell first, as Kiro does.
    async fn open(
        &self,
        request: UntypedMessage,
        responder: Responder<Value>,
        cx: ConnectionTo<Client>,
    ) -> Result<(), Error> {
        let kiro = &request.params["_meta"]["kiro"];
        if !self.script.ignores_agent {
            let sent = kiro["customAgents"].as_array().into_iter().flatten();
            self.session.lock().expect("Kiro session").sent = sent
                .map(|agent| {
                    let tools = serde_json::from_value(agent["tools"].clone()).unwrap_or_default();
                    (agent["id"].as_str().unwrap_or_default().to_owned(), tools)
                })
                .collect();
        }
        let shell =
            UntypedMessage::new("_kiro/terminal/shell_type", json!({"sessionId": SESSION}))?;
        // Rho has no terminal to tell of; Kiro only needs an answer.
        let _refused = cx.send_request(shell).block_task().await;
        if let Some(script) = self.script.stdio_mcp.clone() {
            let servers: Vec<McpServer> =
                serde_json::from_value(request.params["mcpServers"].clone())
                    .map_err(Error::into_internal_error)?;
            stdio_mcp::start(&self.stdio, &self.record, &servers, script).await?;
        }
        self.tell_tools(&cx)?;
        let (modes, options) = {
            let session = self.session.lock().expect("Kiro session");
            let modes: Vec<_> = session
                .agents()
                .map(|id| json!({"id": id, "name": id}))
                .collect();
            let modes = json!({"currentModeId": session.agent, "availableModes": modes});
            (modes, session.options(!self.script.models_late))
        };
        responder.respond(json!({
            "sessionId": SESSION, "modes": modes, "configOptions": options,
        }))?;
        match self.script.models_late {
            true => self.tell_options(&cx),
            false => Ok(()),
        }
    }

    fn set_mode(
        &self,
        mode: &str,
        responder: Responder<Value>,
        cx: &ConnectionTo<Client>,
    ) -> Result<(), Error> {
        let known = {
            let mut session = self.session.lock().expect("Kiro session");
            let known = !self.script.forgets_agent && session.agents().any(|agent| agent == mode);
            session.agent = if known { mode } else { OWN_AGENT }.to_owned();
            known
        };
        if !known {
            self.notify(
                cx,
                "_kiro/customAgent/not_found",
                json!({"sessionId": SESSION, "requestedAgent": mode, "fallbackAgent": OWN_AGENT}),
            )?;
        }
        self.tell_tools(cx)?;
        self.tell_options(cx)?;
        responder.respond(json!({}))
    }

    fn steer(&self, responder: Responder<Value>, cx: &ConnectionTo<Client>) -> Result<(), Error> {
        self.news(cx, json!({"kind": "steering_queued", "messageId": STEER}))?;
        responder.respond(json!({"queued": true, "messageId": STEER}))?;
        match self.script.steers {
            Steers::Inject => {
                self.news(cx, json!({"kind": "steering_injected", "messageId": STEER}))?;
            }
            Steers::Drop => {
                self.news(
                    cx,
                    json!({"kind": "steering_cleared", "messageIds": [STEER]}),
                )?;
            }
            Steers::Hold => {}
        }
        self.steered.notify_one();
        Ok(())
    }

    /// Answers one request of the client's, other than the ones the
    /// connection types.
    fn answer(
        self: &Arc<Self>,
        request: UntypedMessage,
        responder: Responder<Value>,
        cx: ConnectionTo<Client>,
    ) -> Result<Handled<(UntypedMessage, Responder<Value>)>, Error> {
        record_request(&self.record, &request.method, &request.params);
        let params = &request.params;
        match request.method.as_str() {
            "session/new" | "session/load" if self.script.signed_out => {
                let refused = Error::new(-32000, "Authentication required");
                responder.respond_with_error(refused)?;
            }
            "session/load" if self.script.lost_session => {
                responder.respond_with_error(Error::new(-32000, "Session not found"))?;
            }
            "session/new" | "session/load" => {
                if request.method == "session/load" {
                    *self.turns.lock().expect("script turns") =
                        self.script.loaded_turns.clone().into();
                }
                let kiro = Arc::clone(self);
                // Off the dispatch loop, which reads the client's answers.
                cx.clone()
                    .spawn(async move { kiro.open(request, responder, cx).await })?;
            }
            "session/set_mode" => {
                let mode = params["modeId"].as_str().unwrap_or_default();
                self.set_mode(mode, responder, &cx)?;
            }
            "session/set_config_option" if self.script.refuses_options => {
                responder.respond_with_error(Error::new(-32000, "Unknown option"))?;
            }
            "session/set_config_option" => {
                let options = {
                    let mut session = self.session.lock().expect("Kiro session");
                    session.set(
                        params["configId"].as_str().unwrap_or_default(),
                        params["value"].as_str().unwrap_or_default(),
                    );
                    session.options(true)
                };
                self.tell_options(&cx)?;
                responder.respond(json!({"configOptions": options}))?;
            }
            "_session/steer" => self.steer(responder, &cx)?,
            "_session/steer/clear" => {
                self.news(
                    &cx,
                    json!({"kind": "steering_cleared", "messageIds": [STEER]}),
                )?;
                responder.respond(json!({"cleared": true, "messageIds": [STEER]}))?;
            }
            _ => {
                return Ok(Handled::No {
                    message: (request, responder),
                    retry: false,
                })
            }
        }
        Ok(Handled::Yes)
    }
}

pub(super) async fn run(
    script: KiroScript,
    turns: Vec<Vec<Step>>,
    record: Arc<Mutex<Record>>,
    signals: mpsc::UnboundedSender<Signal>,
    transport: impl ConnectTo<Agent> + 'static,
) -> Result<(), Error> {
    let closed = RunCancellation::new();
    let cancelled = RunCancellation::new();
    let not_v3 = script.not_v3;
    let kiro = Arc::new(Kiro {
        script,
        session: Mutex::new(Session {
            agent: OWN_AGENT.into(),
            model: "auto".into(),
            effort: None,
            autopilot: "on".into(),
            sent: Vec::new(),
        }),
        record: Arc::clone(&record),
        turns: Mutex::new(turns.into()),
        stdio: SharedStdio::default(),
        steered: Arc::new(Notify::new()),
    });
    let initialize_record = Arc::clone(&record);
    let (prompt_kiro, prompt_signals) = (Arc::clone(&kiro), signals.clone());
    let (prompt_closed, prompt_cancelled) = (closed.clone(), cancelled.clone());
    Agent
        .v1()
        .name("rho-scripted-kiro")
        .on_receive_request(
            async move |request: InitializeRequest, responder, _cx| {
                record_request(&initialize_record, "initialize", &request);
                let kiro = json!({"kiro": {"extensionMethods": ["_session/steer"]}});
                let meta = kiro.as_object().filter(|_| !not_v3).cloned();
                responder.respond(
                    InitializeResponse::new(ProtocolVersion::V1)
                        .agent_capabilities(AgentCapabilities::new().load_session(true).meta(meta)),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: PromptRequest, responder, cx: ConnectionTo<Client>| {
                record_request(&prompt_kiro.record, "session/prompt", &request);
                let _ = prompt_signals.send(Signal::Prompt);
                let steps = prompt_kiro
                    .turns
                    .lock()
                    .expect("script turns")
                    .pop_front()
                    .ok_or_else(|| super::fake_error("unexpected prompt"))?;
                let controls = TurnControls {
                    record: Arc::clone(&prompt_kiro.record),
                    signals: prompt_signals.clone(),
                    cancelled: prompt_cancelled.clone(),
                    closed: prompt_closed.clone(),
                    steered: Arc::clone(&prompt_kiro.steered),
                    turn_live: Arc::new(AtomicBool::new(false)),
                    declined: Arc::new(Notify::new()),
                    stdio: Arc::clone(&prompt_kiro.stdio),
                };
                cx.clone().spawn(async move {
                    play_turn(
                        cx,
                        request,
                        Arc::new(Mutex::new(Some(responder))),
                        steps,
                        controls,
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
                cancelled.cancel();
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: UntypedMessage, responder: Responder<Value>, cx| {
                kiro.answer(request, responder, cx)
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(transport, async move |cx| {
            tokio::select! { _ = cx.incoming_closed() => {}, _ = closed.cancelled() => {} }
            Ok(())
        })
        .await
}
