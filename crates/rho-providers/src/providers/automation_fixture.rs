use std::{
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use rho_sdk::{
    model::{
        ContentBlock, ModelEvent, ModelIdentity, ModelRequest, ModelResponse, ModelUsage, ToolCall,
    },
    provider::{ModelProvider, ProviderFuture, ProviderTurnContext},
    ProviderError, ProviderErrorKind, Retryability,
};

const MODE_ENV: &str = "RHO_AUTOMATION_TEST_MODE";
const RESPONSE_ENV: &str = "RHO_AUTOMATION_TEST_RESPONSE";
const COMMAND_ENV: &str = "RHO_AUTOMATION_TEST_COMMAND";
const PATH_ENV: &str = "RHO_AUTOMATION_TEST_PATH";
/// When set, every response reports this provider cost in USD micros.
const COST_ENV: &str = "RHO_AUTOMATION_TEST_COST_USD_MICROS";
/// When set, each response reports a prompt of this many input tokens plus
/// its request's index (0 for the first), so a recorded size names the
/// request it came from.
const PROMPT_TOKENS_ENV: &str = "RHO_AUTOMATION_TEST_PROMPT_TOKENS";
/// Names a file that, while it exists, has every request refused, whatever
/// the mode: `usage` in it for a plan out of usage for an hour, anything
/// else for a provider that can't be reached.
const OUTAGE_ENV: &str = "RHO_AUTOMATION_TEST_OUTAGE";

pub(super) fn from_env(
    provider: &str,
    model: &str,
) -> Result<Option<std::sync::Arc<dyn ModelProvider>>, String> {
    let Some(mode) = std::env::var_os(MODE_ENV) else {
        return Ok(None);
    };
    let mode = mode
        .into_string()
        .map_err(|_| format!("{MODE_ENV} must be valid UTF-8"))?;
    let mode = Mode::parse(&mode)?;
    Ok(Some(std::sync::Arc::new(AutomationFixtureProvider {
        identity: ModelIdentity::new(provider, "automation-test-fixture", model),
        mode,
        cost_usd_micros: whole_number_env(COST_ENV, "USD micros")?,
        prompt_tokens: whole_number_env(PROMPT_TOKENS_ENV, "tokens")?,
        outage: std::env::var_os(OUTAGE_ENV).map(Into::into),
        turn: AtomicUsize::new(0),
    })))
}

/// The whole number in the environment variable `name`, counting `unit`.
fn whole_number_env(name: &str, unit: &str) -> Result<Option<u64>, String> {
    std::env::var_os(name)
        .map(|value| {
            value
                .to_str()
                .and_then(|value| value.parse::<u64>().ok())
                .ok_or_else(|| format!("{name} must be a whole number of {unit}"))
        })
        .transpose()
}

#[derive(Clone, Copy)]
enum Mode {
    Inspect,
    Fixed,
    Fail,
    AuthFailure,
    Retry,
    Delay,
    ToolFailure,
    ReadFile,
    ReadPath,
    WritePath,
    /// A prompt that is a JSON tool call, or an array of them, makes those
    /// calls in one response, then replies with the last result; a prompt
    /// that is not JSON, such as a host follow-up, gets the fixed response.
    ///
    /// A session whose first prompt is a script, `{"script": [step, ...]}`
    /// where each step is an array of calls, answers its nth input, the
    /// prompt or a later prompt, follow-up or notice alike, with step n's
    /// calls, then the last result; an empty step, or an input past the
    /// script's end, gets the fixed response. A later prompt that is itself
    /// an array of calls still makes them. In a step's calls, the string
    /// `$NOTIFIED_SESSION` stands for the first session a session
    /// notification input names, and `$NOTIFIED_REQUEST` for the first
    /// input request it names, a number, so a step can act on a session it
    /// could not know when the script was written. A step's
    /// `{"hold_reply": path}` is no call: the step's reply, once its calls
    /// ran, makes the file `path.held`, then waits for a file at `path`, so
    /// a test can act while the model writes. Its `{"reply": text}` is no
    /// call either: the step replies with `text`, not the last result.
    ToolCall,
    ProcessThenDelay,
    /// Starts the command in `RHO_AUTOMATION_TEST_COMMAND` as a background
    /// process, then gives the fixed response.
    ProcessThenReply,
}

impl Mode {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "inspect" => Ok(Self::Inspect),
            "fixed" => Ok(Self::Fixed),
            "fail" => Ok(Self::Fail),
            "auth-failure" => Ok(Self::AuthFailure),
            "retry" => Ok(Self::Retry),
            "delay" => Ok(Self::Delay),
            "tool-failure" => Ok(Self::ToolFailure),
            "read-file" => Ok(Self::ReadFile),
            "read-path" => Ok(Self::ReadPath),
            "write-path" => Ok(Self::WritePath),
            "tool-call" => Ok(Self::ToolCall),
            "process-then-delay" => Ok(Self::ProcessThenDelay),
            "process-then-reply" => Ok(Self::ProcessThenReply),
            _ => Err(format!("unknown {MODE_ENV} value '{value}'")),
        }
    }
}

struct AutomationFixtureProvider {
    identity: ModelIdentity,
    mode: Mode,
    cost_usd_micros: Option<u64>,
    /// The first request's reported prompt size; see [`PROMPT_TOKENS_ENV`].
    prompt_tokens: Option<u64>,
    /// See [`OUTAGE_ENV`].
    outage: Option<std::path::PathBuf>,
    turn: AtomicUsize,
}

impl AutomationFixtureProvider {
    /// Refuses a request while the outage's file exists.
    fn refuse_in_outage(&self) -> Result<(), ProviderError> {
        let outage = self.outage.as_ref().map(std::fs::read_to_string);
        match outage {
            Some(Ok(kind)) if kind == "usage" => Err(ProviderError::new(
                ProviderErrorKind::RateLimit,
                "fixture plan is out of usage",
                Retryability::Retryable,
            )
            .with_retry_after(Duration::from_secs(60 * 60))),
            Some(Ok(_)) => Err(ProviderError::new(
                ProviderErrorKind::Unavailable,
                "fixture provider can't be reached",
                Retryability::Retryable,
            )),
            Some(Err(_)) | None => Ok(()),
        }
    }

    /// The usage reported for request `turn`, when a cost or prompt size is
    /// set.
    fn usage(&self, turn: usize) -> Option<ModelUsage> {
        let usage = ModelUsage {
            cost_usd_micros: self.cost_usd_micros,
            input_tokens: self
                .prompt_tokens
                .map(|tokens| tokens.saturating_add(turn as u64)),
            ..ModelUsage::default()
        };
        (usage != ModelUsage::default()).then_some(usage)
    }

    /// The response to request `turn`.
    fn respond<'a>(&'a self, request: ModelRequest<'a>, turn: usize) -> ProviderFuture<'a> {
        Box::pin(async move {
            self.refuse_in_outage()?;
            let messages = super::fixture_message_stamps::without_stamps(request.messages);
            let request = ModelRequest {
                messages: &messages,
                ..request
            };
            match self.mode {
                Mode::Inspect => completed(inspect_request(&self.identity, &request)),
                Mode::Fixed => completed(fixed_response()),
                Mode::Fail => Err(ProviderError::new(
                    ProviderErrorKind::Other,
                    "deterministic provider failure",
                    Retryability::Permanent,
                )
                .with_diagnostic("fixture provider diagnostic")),
                Mode::AuthFailure => Err(ProviderError::new(
                    ProviderErrorKind::Authentication,
                    "deterministic authentication failure",
                    Retryability::Permanent,
                )
                .with_diagnostic("Authorization: Bearer fixture-secret")),
                Mode::Retry if turn == 0 => Err(ProviderError::new(
                    ProviderErrorKind::Unavailable,
                    "deterministic retryable failure",
                    Retryability::Retryable,
                )),
                Mode::Retry => completed(fixed_response()),
                Mode::Delay => delayed(request).await,
                Mode::ToolFailure if turn == 0 => completed_tool_call(
                    "fixture-tool-failure",
                    "read_file",
                    serde_json::json!({"path": "../outside-workspace"}),
                ),
                Mode::ToolFailure => completed(fixed_response()),
                Mode::ReadFile if turn == 0 => completed_tool_call(
                    "fixture-read-file",
                    "read_file",
                    serde_json::json!({"path": "large.txt"}),
                ),
                Mode::ReadFile => completed(last_tool_result(&request)?),
                Mode::ReadPath if turn == 0 => completed_tool_call(
                    "fixture-read-path",
                    "read_file",
                    serde_json::json!({"path": required_env(PATH_ENV)?}),
                ),
                Mode::ReadPath => completed(last_tool_result(&request)?),
                Mode::WritePath if turn == 0 => completed_tool_call(
                    "fixture-write-path",
                    "write",
                    serde_json::json!({
                        "path": required_env(PATH_ENV)?,
                        "content": "written outside the working directory",
                    }),
                ),
                Mode::WritePath => completed(fixed_response()),
                Mode::ToolCall if awaits_reply(&request) => {
                    let inputs: Vec<&str> =
                        request.messages.iter().filter_map(input_text).collect();
                    let text = inputs.last().expect("tool-call fixture needs an input");
                    // Plain text is a host follow-up; JSON must be a valid call.
                    match (
                        serde_json::from_str::<serde_json::Value>(text),
                        script(&inputs),
                    ) {
                        (Ok(serde_json::Value::Array(calls)), _) => completed_tool_calls(calls),
                        (Ok(call), None) => completed_tool_calls(vec![call]),
                        (_, Some(steps)) => match steps.get(inputs.len() - 1) {
                            Some(serde_json::Value::Array(calls)) if !calls.is_empty() => {
                                let mut calls = calls.clone();
                                calls.retain(|call| {
                                    held_reply(call).is_none() && given_reply(call).is_none()
                                });
                                calls.iter_mut().for_each(|call| fill_notified(call, text));
                                completed_tool_calls(calls)
                            }
                            _ => completed(fixed_response()),
                        },
                        (Err(_), None) => completed(fixed_response()),
                    }
                }
                Mode::ToolCall => {
                    let inputs: Vec<&str> =
                        request.messages.iter().filter_map(input_text).collect();
                    let step = script(&inputs)
                        .and_then(|steps| steps.get(inputs.len() - 1)?.as_array().cloned());
                    if let Some(path) = step.iter().flatten().find_map(held_reply) {
                        hold_until(path).await?;
                    }
                    match step.iter().flatten().find_map(given_reply) {
                        Some(reply) => completed(reply.to_owned()),
                        None => completed(last_tool_result(&request)?),
                    }
                }
                Mode::ProcessThenDelay | Mode::ProcessThenReply if turn == 0 => {
                    completed_tool_call(
                        "fixture-process",
                        "process",
                        serde_json::json!({
                            "action": "start",
                            "command": required_env(COMMAND_ENV)?,
                        }),
                    )
                }
                Mode::ProcessThenDelay => delayed(request).await,
                Mode::ProcessThenReply => completed(fixed_response()),
            }
        })
    }
}

impl ModelProvider for AutomationFixtureProvider {
    fn identity(&self) -> ModelIdentity {
        self.identity.clone()
    }

    fn send_turn<'a>(&'a self, request: ModelRequest<'a>) -> ProviderFuture<'a> {
        self.respond(request, self.turn.fetch_add(1, Ordering::SeqCst))
    }

    /// The SDK default stream, plus one usage report when a cost or prompt
    /// size is set.
    /// Deltas go through the public `send`, so unlike the default they carry
    /// observation times; fixture turns have no meaningful timing either way.
    fn send_turn_stream<'a>(
        &'a self,
        request: ModelRequest<'a>,
        context: ProviderTurnContext,
    ) -> ProviderFuture<'a> {
        let events = context.events;
        Box::pin(async move {
            let cancellation = request.cancellation.clone();
            let turn = self.turn.fetch_add(1, Ordering::SeqCst);
            let response = tokio::select! {
                response = self.respond(request, turn) => response?,
                () = cancellation.cancelled() => {
                    return Err(ProviderError::interrupted("provider request cancelled"));
                }
            };
            let ModelResponse::Assistant(blocks) = &response;
            for block in blocks {
                if let ContentBlock::Text(text) = block {
                    events.send(ModelEvent::OutputDelta(text.clone())).await?;
                }
            }
            if let Some(usage) = self.usage(turn) {
                events.send(ModelEvent::Usage(usage)).await?;
            }
            Ok(response)
        })
    }
}

fn completed(text: String) -> Result<ModelResponse, ProviderError> {
    Ok(ModelResponse::Assistant(vec![ContentBlock::Text(text)]))
}

fn completed_tool_call(
    id: &str,
    name: &str,
    arguments: serde_json::Value,
) -> Result<ModelResponse, ProviderError> {
    Ok(ModelResponse::Assistant(vec![ContentBlock::ToolCall(
        ToolCall::new(id.into(), name.into(), arguments),
    )]))
}

/// A response making each of `calls`, tool calls as JSON, in order.
fn completed_tool_calls(calls: Vec<serde_json::Value>) -> Result<ModelResponse, ProviderError> {
    Ok(ModelResponse::Assistant(
        calls
            .into_iter()
            .map(|call| {
                let call: ToolCall = serde_json::from_value(call)
                    .expect("tool-call fixture JSON must be a tool call");
                ContentBlock::ToolCall(call)
            })
            .collect(),
    ))
}

/// Whether the request's last message, but request-only context, is an
/// input the model has yet to answer: a prompt or a host's input.
fn awaits_reply(request: &ModelRequest<'_>) -> bool {
    use rho_sdk::model::Message;
    request
        .messages
        .iter()
        .rev()
        .find(|message| {
            !matches!(
                message,
                Message::ModelContext(_) | Message::ReasoningShift(_)
            )
        })
        .is_some_and(|message| input_text(message).is_some())
}

/// The text of an input the model answers, a prompt or a host's input, if
/// `message` is one.
fn input_text(message: &rho_sdk::model::Message) -> Option<&str> {
    use rho_sdk::model::Message;
    match message {
        Message::User(blocks) | Message::BoundaryInput(blocks) => {
            blocks.iter().find_map(|block| match block {
                ContentBlock::Text(text) => Some(text.as_str()),
                _ => None,
            })
        }
        _ => None,
    }
}

/// The steps of the session's script, if its first input is one (see
/// [`Mode::ToolCall`]).
fn script(inputs: &[&str]) -> Option<Vec<serde_json::Value>> {
    let first = serde_json::from_str::<serde_json::Value>(inputs.first()?).ok()?;
    match first.get("script")? {
        serde_json::Value::Array(steps) => Some(steps.clone()),
        _ => panic!("a tool-call fixture script must be an array of steps"),
    }
}

/// The file a script step's reply waits for, if `entry` of the step says so
/// (see [`Mode::ToolCall`]).
fn held_reply(entry: &serde_json::Value) -> Option<&str> {
    entry.get("hold_reply")?.as_str()
}

/// Makes the file `path.held`, then waits for a file at `path`.
async fn hold_until(path: &str) -> Result<(), ProviderError> {
    std::fs::write(format!("{path}.held"), "").map_err(|error| {
        ProviderError::new(
            ProviderErrorKind::Other,
            format!("could not hold a fixture reply at {path}: {error}"),
            Retryability::Permanent,
        )
    })?;
    while !std::path::Path::new(path).exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

/// What a script step replies, if `entry` of the step says so (see
/// [`Mode::ToolCall`]).
fn given_reply(entry: &serde_json::Value) -> Option<&str> {
    entry.get("reply")?.as_str()
}

/// Replaces the placeholders of [`Mode::ToolCall`]'s scripts in `value`
/// with what the session notification `input` names.
fn fill_notified(value: &mut serde_json::Value, input: &str) {
    use serde_json::Value;
    match value {
        Value::String(text) if text == "$NOTIFIED_SESSION" => {
            let session = input
                .lines()
                .find_map(|line| line.strip_prefix("session "))
                .and_then(|rest| rest.split([' ', ':']).next())
                .expect("a notification naming a session");
            *value = Value::String(session.to_owned());
        }
        Value::String(text) if text == "$NOTIFIED_REQUEST" => {
            let request: u64 = input
                .split_once("input request ")
                .and_then(|(_, rest)| rest.split(|c: char| !c.is_ascii_digit()).next())
                .and_then(|digits| digits.parse().ok())
                .expect("a notification naming an input request");
            *value = Value::from(request);
        }
        Value::Array(items) => items.iter_mut().for_each(|item| fill_notified(item, input)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|field| fill_notified(field, input)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

fn last_tool_result(request: &ModelRequest<'_>) -> Result<String, ProviderError> {
    request
        .messages
        .iter()
        .rev()
        .find_map(|message| match message {
            rho_sdk::model::Message::ToolResult(result) => Some(result.content.clone()),
            _ => None,
        })
        .ok_or_else(|| {
            ProviderError::new(
                ProviderErrorKind::InvalidResponse,
                "fixture expected a tool result",
                Retryability::Permanent,
            )
        })
}

fn fixed_response() -> String {
    std::env::var(RESPONSE_ENV).unwrap_or_else(|_| "fixture response".into())
}

fn required_env(name: &str) -> Result<String, ProviderError> {
    std::env::var(name).map_err(|_| {
        ProviderError::new(
            ProviderErrorKind::Other,
            format!("{name} is required for this fixture mode"),
            Retryability::Permanent,
        )
    })
}

fn inspect_request(identity: &ModelIdentity, request: &ModelRequest<'_>) -> String {
    serde_json::json!({
        "identity": identity,
        "messages": request.messages,
        "tools": request.tools,
        "reasoning": request.reasoning_level.to_string(),
        "prompt_cache_key": request.prompt_cache_key,
    })
    .to_string()
}

fn delayed(
    request: ModelRequest<'_>,
) -> Pin<Box<dyn Future<Output = Result<ModelResponse, ProviderError>> + Send + '_>> {
    Box::pin(async move {
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(30)) => completed(fixed_response()),
            () = request.cancellation.cancelled() => {
                Err(ProviderError::interrupted("fixture provider cancelled"))
            }
        }
    })
}
