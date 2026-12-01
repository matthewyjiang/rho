# rho-sdk

`rho-sdk` is the embeddable, headless agent runtime used by the Rho coding agent.
The crate is published on crates.io. See the
[private-API migration guide](MIGRATION.md) when moving existing Rho integrations
from application-private modules to the SDK, and the
[SDK docs](https://matthewyjiang.github.io/rho/sdk/) for the current contract.

Construction is explicit and side-effect-free by default: no automatic writes to
`~/.rho`, no implicit environment reads, no credential-store access, and no
filesystem, process, or network tools unless a host opts in.

## Examples

Runnable examples live in [`examples/`](./examples):

| Example | Shows |
| --- | --- |
| `simple_completion` | Final-answer `Session::complete` |
| `streaming` | Ordered `RunEvent`s plus typed `RunOutcome` |
| `custom_provider` | Implementing `ModelProvider` |
| `custom_tool` | Implementing `Tool` and multi-step tool loops |
| `session_snapshot` | Snapshot, `InMemorySessionStore`, and restore |
| `image_history` | Image input and explicit in-memory history |
| `cancellation` | Cooperative run cancellation |
| `questionnaire_approval` | Host questionnaires and capability approvals |

```sh
cargo run -p rho-sdk --example simple_completion
cargo run -p rho-sdk --example streaming
cargo run -p rho-sdk --example custom_provider
cargo run -p rho-sdk --example custom_tool
cargo run -p rho-sdk --example session_snapshot
cargo run -p rho-sdk --example image_history
cargo run -p rho-sdk --example cancellation
cargo run -p rho-sdk --example questionnaire_approval
```

## Simple completion

```rust
use rho_sdk::{
    model::{ContentBlock, ModelIdentity, ModelResponse},
    provider::{ScriptedProvider, ScriptedTurn},
    Rho, SessionOptions,
};

# async fn example() -> Result<(), rho_sdk::Error> {
let provider = ScriptedProvider::new(
    ModelIdentity::new("scripted", "test", "model"),
    [ScriptedTurn::completed(ModelResponse::Assistant(vec![
        ContentBlock::Text("hello".into()),
    ]))],
);
let rho = Rho::builder().provider(provider).build()?;
let session = rho.session(SessionOptions::default()).await?;
let outcome = session.complete("say hello").await?;
assert_eq!(outcome.text(), "hello");
# Ok(())
# }
```

## Streaming runs

`Session::start` returns a `Run` handle. Events are ordered and buffered with
bounded backpressure. Dropping the run cancels and aborts provider or tool work.

```rust
use rho_sdk::{
    model::{ContentBlock, ModelEvent, ModelIdentity, ModelResponse},
    provider::{ScriptedProvider, ScriptedTurn},
    Rho, RunEvent, SessionOptions, UserInput,
};

# async fn example() -> Result<(), rho_sdk::Error> {
let provider = ScriptedProvider::new(
    ModelIdentity::new("scripted", "test", "model"),
    [ScriptedTurn::streaming(
        vec![ModelEvent::OutputDelta("hi".into())],
        ModelResponse::Assistant(vec![ContentBlock::Text("hi".into())]),
    )],
);
let rho = Rho::builder().provider(provider).build()?;
let session = rho.session(SessionOptions::default()).await?;
let mut run = session.start(UserInput::text("stream")).await?;
while let Some(event) = run.next_event().await {
    if let RunEvent::AssistantTextDelta { text } = event {
        print!("{text}");
    }
}
let outcome = run.outcome().await?;
assert_eq!(outcome.text(), "hi");
# Ok(())
# }
```

### Retractable steering

`Run::steer_retractable` returns a stable opaque `SteeringId` once the runtime accepts the
input. Accepted input stays staged while provider output streams or a tool is
running. A host can ask the same run to retract it before it is appended to
conversation history:

```rust,no_run
# use rho_sdk::{Run, SteeringRetraction, UserInput};
# async fn steer(run: &Run) -> Result<(), rho_sdk::Error> {
let id = run
    .steer_retractable(UserInput::text("focus on the tests"))
    .await?;
match run.retract_steering(id).await? {
    SteeringRetraction::Retracted => {}
    SteeringRetraction::Delivered => {
        // The provider already received it mid-turn; it still reaches history.
    }
    SteeringRetraction::AlreadyApplied => {
        // The runtime had already atomically appended it to history.
    }
    SteeringRetraction::NotFound => {
        // The ID belongs to another run or was not accepted by this run.
    }
}
# Ok(())
# }
```

Steering and retraction commands preserve command-channel order. The runtime,
not the caller, decides a race between applying and retracting input. A
`RunEvent::SteeringApplied` event reports the IDs that crossed into history so
interactive clients can remove them from pending-input controls immediately.
Event loops with bounded channels can use `Run::request_steer_retractable` and
`Run::request_steering_retraction`, then poll the returned receipt alongside
`Run::next_event` instead of blocking event consumption on an acknowledgement.

## Custom providers and tools

Implement `ModelProvider` and `Tool`. Both return explicit `Send` futures and
may be used as trait objects. Tools receive only the capabilities supplied
through `ToolContext`.

```rust
use rho_sdk::{
    model::{ContentBlock, ModelIdentity, ModelRequest, ModelResponse, ToolSpec},
    provider::{ModelProvider, ProviderFuture},
    tool::{Tool, ToolContext, ToolFuture, ToolInvocation, ToolOutput},
    Rho, SessionOptions,
};
use serde_json::json;

struct EchoProvider;
struct PingTool;

impl ModelProvider for EchoProvider {
    fn identity(&self) -> ModelIdentity {
        ModelIdentity::new("example", "local", "echo")
    }

    fn send_turn<'a>(&'a self, _request: ModelRequest<'a>) -> ProviderFuture<'a> {
        Box::pin(async {
            Ok(ModelResponse::Assistant(vec![ContentBlock::Text(
                "pong".into(),
            )]))
        })
    }
}

impl Tool for PingTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "ping".into(),
            description: "return pong".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, _context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async { Ok(ToolOutput::text("pong")) })
    }
}

# async fn example() -> Result<(), rho_sdk::Error> {
let rho = Rho::builder()
    .provider(EchoProvider)
    .tool(PingTool)
    .build()?;
let session = rho.session(SessionOptions::default()).await?;
assert_eq!(session.complete("hi").await?.text(), "pong");
# Ok(())
# }
```

## Provider-free tool calls

`ToolHost` runs registered SDK tools without creating a provider or model
session. One host and its clones form one authorization session: they share
exact `AllowForSession` decisions and the bounded approval audit. Each
capability request uses this fixed order:

```text
workspace policy
-> before_tool_use hook
-> host approval when policy requires it
-> execution
```

A policy `Allow` result still runs `before_tool_use`, but it does not ask the
approval handler. A policy `Deny` result stops before the hook. A
`RequireApproval` result runs the hook before it asks the host.

```rust
use rho_sdk::{
    tool::{ScriptedTool, ScriptedToolOutcome, ToolOutput},
    model::ToolSpec,
    ToolHost, ToolHostCall,
};
use serde_json::json;

# async fn example() -> Result<(), rho_sdk::Error> {
let host = ToolHost::builder()
    .tool(ScriptedTool::new(
        ToolSpec {
            name: "status".into(),
            description: "return status".into(),
            input_schema: json!({"type": "object"}),
        },
        ScriptedToolOutcome::Success(ToolOutput::text("ready")),
    ))
    .build()?;

let output = host
    .invoke(ToolHostCall::new("status", json!({})))
    .await?;
assert_eq!(output.content(), "ready");
# Ok(())
# }
```

Use `ToolHost::start` when a tool can emit progress or request host input. The
returned `ToolHostRun` supports event reads, typed host responses, cooperative
cancellation, and a final typed output. Dropping the run cancels its work.

Hook envelopes can carry app-owned `HookHostLabels`. Both `RhoBuilder` and
`ToolHostBuilder` accept them. Labels are generic strings, not workflow types.
The SDK bounds every key and value, reports each shortened field in
`HookTruncation`, and applies the final envelope byte bound. Do not put prompts,
credentials, environment values, or tool output in labels. The `host_labels`
wire field is part of hook schema version 2.

## Session snapshots

`Session::snapshot` returns a versioned, JSON-serializable boundary that can be
restored through `SessionOptions::from_snapshot` without SQLite.
`InMemorySessionStore` is a concrete atomic adapter for tests and simple hosts.

```rust
use rho_sdk::{
    model::{ContentBlock, ModelIdentity, ModelResponse},
    provider::{ScriptedProvider, ScriptedTurn},
    InMemorySessionStore, Rho, SessionOptions,
};

# async fn example() -> Result<(), rho_sdk::Error> {
let store = InMemorySessionStore::new();
let identity = ModelIdentity::new("scripted", "test", "model");
let first = Rho::builder()
    .provider(ScriptedProvider::new(
        identity.clone(),
        [ScriptedTurn::completed(ModelResponse::Assistant(vec![
            ContentBlock::Text("one".into()),
        ]))],
    ))
    .build()?;
let session = first.session(SessionOptions::default()).await?;
session.complete("remember").await?;
let snapshot = session.snapshot();
store.save(snapshot.clone());

let second = Rho::builder()
    .provider(ScriptedProvider::new(
        identity,
        [ScriptedTurn::completed(ModelResponse::Assistant(vec![
            ContentBlock::Text("two".into()),
        ]))],
    ))
    .build()?;
let restored = second
    .session(SessionOptions::from_snapshot(
        store.load(snapshot.session_id()).unwrap(),
    ))
    .await?;
assert_eq!(restored.complete("continue").await?.text(), "two");
# Ok(())
# }
```

Snapshots keep history, revision, provider identity, metadata, and exact-identity
provider replay blocks. Raw reasoning is cleared before snapshot construction and
import. Credentials and other non-replayable secrets are never snapshot fields.

## Cancellation

`Run::cancellation_handle` shares cooperative cancellation with providers and
tools. A cancelled run recovers partial assistant content into session history
and returns `Error::Cancelled`. Dropping a `Run` cancels and aborts its worker.

```rust
# use rho_sdk::{
#     model::{ModelEvent, ModelIdentity, ModelRequest, ModelResponse},
#     provider::{ModelProvider, ProviderFuture, ProviderTurnContext},
#     Error, Rho, RunEvent, SessionOptions, UserInput,
# };
# struct WaitProvider;
# impl ModelProvider for WaitProvider {
#     fn identity(&self) -> ModelIdentity {
#         ModelIdentity::new("example", "local", "wait")
#     }
#     fn send_turn<'a>(&'a self, request: ModelRequest<'a>) -> ProviderFuture<'a> {
#         Box::pin(async move {
#             request.cancellation.cancelled().await;
#             Err(rho_sdk::ProviderError::interrupted("cancelled"))
#         })
#     }
#     fn send_turn_stream<'a>(
#         &'a self,
#         request: ModelRequest<'a>,
#         context: ProviderTurnContext,
#     ) -> ProviderFuture<'a> {
#         let events = context.events;
#         Box::pin(async move {
#             events.send(ModelEvent::OutputDelta("partial".into())).await?;
#             request.cancellation.cancelled().await;
#             Err(rho_sdk::ProviderError::interrupted("cancelled"))
#         })
#     }
# }
# async fn example() -> Result<(), rho_sdk::Error> {
let rho = Rho::builder().provider(WaitProvider).build()?;
let session = rho.session(SessionOptions::default()).await?;
let mut run = session.start(UserInput::text("work")).await?;
while let Some(event) = run.next_event().await {
    if matches!(event, RunEvent::AssistantTextDelta { .. }) {
        run.cancel();
        break;
    }
}
while run.next_event().await.is_some() {}
assert!(matches!(run.outcome().await, Err(Error::Cancelled)));
# Ok(())
# }
```

## Questionnaires and approvals

Tools can request typed host questionnaires through `ToolContext::request_host_input`.
Hosts observe `RunEvent::ToolHostInputRequested` and answer with `Run::respond`.
An answer records who gave it in `HostInputResponse::source`: `User`,
`TimeoutFallback`, `Session` when another agent session answered, as Rho's
daemon lets the session that started the asking one answer its questions, or
`Agent` when an agent outside any session answered, as a host of
`rho mcp serve` may. A request marked `HostInputRequest::user_only`, as Rho
marks an MCP server's elicitation, is for the user alone: a host must not
answer it from another session or an agent, and Rho's daemon refuses such an
answer and leaves the request open for a person.

Security-sensitive capabilities use `ToolContext::authorize` with a
`WorkspacePolicy` and optional `ApprovalHandler`. Approvals are deny-by-default.

See `examples/questionnaire_approval.rs` for a combined questionnaire and process
approval flow.

## Runtime behavior

A session permits one active run. `Session::complete` and `Session::start` use
the same provider and tool loop. Streaming runs expose a final typed outcome through `Run::outcome`. Cooperative
paths also emit a terminal `RunEvent`; non-cooperative exits may end the stream
without one, so hosts must not infer success from end-of-stream alone.

The SDK currently requires a Tokio runtime. Provider and tool extension points
return explicit `Send` futures and may be used as trait objects. `Rho::shutdown`
is idempotent, cancels all registered runs and compactions, and rejects new
sessions or runs. Dropping a runtime handle alone does not shut down clones, so
hosts that need coordinated teardown should call `shutdown`.

Session history commits under one lock for successful runs, cooperative
cancellation, and cooperative terminal failure (including partial
`AbortedAssistant` recovery when applicable). Run-handle drop and event-consumer
interrupts do not promise a commit. The persistence boundary is the versioned
snapshot rather than a public transactional store trait.

## Features and compatibility

`rho-sdk` has no default features and currently declares no optional features.
Default, `--no-default-features`, and `--all-features` therefore expose the same
minimal headless API. Built-in providers, SQLite, keychain access, web access,
and coding tools remain application-owned adapters. If moved into the SDK, they
will be named opt-in features and will not be added to `default`.

MSRV is declared in this crate's `package.rust-version` field. CI tests the
crate on Linux, macOS, and Windows and separately compiles downstream-only
fixture crates. See the [SDK compatibility policy][compatibility-policy] for
supported platforms, SemVer, deprecation, MSRV, feature, and package guarantees.

[compatibility-policy]: https://github.com/matthewyjiang/rho/blob/main/docs/sdk/compatibility.md

## Security defaults

The default feature set is empty. Creating an SDK runtime will not implicitly
read environment variables, access an operating-system credential store, write
to `~/.rho`, initialize a terminal or logger, check for updates, or grant tools
filesystem, process, or network access.

Capabilities such as built-in providers, SQLite persistence, keychain access,
web access, and coding tools remain application-owned adapters. If introduced
as SDK functionality, they must use explicit adapters and opt-in Cargo features.

See [the Rho repository](https://github.com/matthewyjiang/rho) and
[the SDK tracking issue](https://github.com/matthewyjiang/rho/issues/256) for
the current roadmap.
