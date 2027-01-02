//! Regenerate explicitly with RHO_RECORD_WIRE=1 cargo test -p rho-providers --lib provider_wire.
use crate::{
    auth::{
        aws_cli::{register_aws_cli, AwsCliOutput, AwsCliRun, ScriptedCli},
        ollama_device::OllamaDeviceKey,
        provider_credentials::{load_api_key_for_mode, ApplicationCredentialSource},
    },
    credentials::{self, CredentialStore, MemoryCredentialStore},
    model::models_dev::{
        write_cached_model_metadata_for_tests, ModelMetadata, ModelsDevCacheDirGuard,
    },
    provider::{builtin_providers, AuthMode, ProviderAuthKind},
    providers::{build_sdk_provider_with_source, ProviderBuildOptions},
    system_one::SystemOneModel,
};
use rho_sdk::{
    decision::{DecisionModel, DecisionRequest, Question},
    model::{
        ContentBlock, ImageContent, Message, ModelRequest, ModelResponse, ServiceTier, ToolCall,
        ToolResult, ToolResultStatus, ToolSpec,
    },
    provider::{provider_event_channel, ModelRequestOptions, ProviderTurnContext},
    CancellationToken, ReasoningLevel, SecretString,
};
use serde_json::json;
use std::{fs, num::NonZeroUsize, path::Path, process::Command, sync::Arc};
#[path = "wire/replies_tests.rs"]
mod replies;
#[path = "wire/server_tests.rs"]
mod server;
use replies::{Format, Reply};
use server::Server;

// Covers: the whole contract across provider construction, credential selection,
// wire adapters and SDK interpretation, including each physical request.
// Owner: rho-providers. Isolate process-global AWS, version, proxy and credentials.
#[tokio::test]
async fn provider_wire() {
    let Some(child_dir) = std::env::var_os("RHO_WIRE_CHILD") else {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.env_clear()
            .env("RHO_WIRE_CHILD", dir.path())
            .env("RHO_HOME", dir.path())
            .env("OLLAMA_DEVICE_KEY_DIR", dir.path())
            .args([
                "--exact",
                "providers::builder::wire_tests::provider_wire",
                "--nocapture",
            ]);
        // Winsock uses SystemRoot to locate its providers.
        #[cfg(windows)]
        cmd.env(
            "SystemRoot",
            std::env::var_os("SystemRoot").expect("Windows directory"),
        );
        if std::env::var("RHO_RECORD_WIRE").as_deref() == Ok("1") {
            cmd.env("RHO_RECORD_WIRE", "1");
        }
        let status = cmd.status().unwrap();
        assert!(
            status.success() && dir.path().join("checked").exists(),
            "isolated recorder did not finish"
        );
        return;
    };
    crate::set_rho_version("0.0.0").unwrap();
    crate::tls::ensure_rustls_ring_provider();
    let _cache = ModelsDevCacheDirGuard::new(child_dir.clone().into());
    crate::model::provider_models::set_provider_models_cache_dir_for_tests(Some(
        child_dir.clone().into(),
    ));
    crate::model::provider_models::write_cached_provider_model_raw_json_for_tests(
        "anthropic",
        "claude-sonnet-4-5",
        "Claude Sonnet 4.5",
        &json!({"thinking":{"supported":true,"types":{"enabled":{"supported":true}}}}),
    )
    .unwrap();
    register_aws_cli(Arc::new(ScriptedCli(|_: &AwsCliRun| {
        let exported = json!({
            "Version":1, "AccessKeyId":"AKIDTEST", "SecretAccessKey":"fixture",
            "SessionToken":"<session>"
        });
        Ok(AwsCliOutput::new(
            Some(0),
            exported.to_string().into_bytes(),
            b"",
        ))
    })));
    let server = Server::start().await;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/wire");
    // Finish every case and every write before replacing any checked-in transcript.
    let staging = std::env::var_os("RHO_RECORD_WIRE").map(|_| {
        fs::create_dir_all(&root).unwrap();
        tempfile::tempdir_in(&root).unwrap()
    });
    for provider in builtin_providers() {
        let name = provider.name;
        let mut transcript = String::new();
        for (index, auth) in provider.auth_modes().enumerate() {
            let store = credentials(auth);
            for (model, format, case) in cases(name, index) {
                let label = format!("{name}/{} {model} {case:?}", auth.id);
                let reply = Reply::new(format, case);
                let (requests, result) = server
                    .record(&reply, turn(&server, &store, name, auth, model, case))
                    .await;
                let Some(result) = result else {
                    assert!(requests.is_empty());
                    continue;
                };
                assert!(
                    !requests.is_empty() || matches!(case, Case::Thinking(_) | Case::Picture),
                    "{label}: {result}"
                );
                transcript.push_str(&format!(
                    "== {label} ==\n{}\n=> {result}\n\n",
                    requests.join("\n")
                ));
            }
        }
        let file = format!("{name}.txt");
        let text = transcript.trim_end().to_owned() + "\n";
        if let Some(staging) = &staging {
            fs::write(staging.path().join(file), text).unwrap();
        } else {
            let path = root.join(file);
            let expected = fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
                .replace("\r\n", "\n");
            pretty_assertions::assert_eq!(expected, text, "{name}");
        }
    }
    for entry in fs::read_dir(&root).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "txt") {
            assert!(
                builtin_providers()
                    .iter()
                    .any(|p| path.file_stem() == Some(p.name.as_ref())),
                "stale provider golden: {}",
                path.display()
            );
        }
    }
    if let Some(staging) = staging {
        for entry in fs::read_dir(staging.path()).unwrap() {
            let file = entry.unwrap();
            fs::rename(file.path(), root.join(file.file_name())).unwrap();
        }
    }
    fs::write(Path::new(&child_dir).join("checked"), "").unwrap();
}

fn credentials(auth: AuthMode) -> Arc<MemoryCredentialStore> {
    let store = Arc::new(MemoryCredentialStore::default());
    let token = format!("<{}>", auth.id);
    use ProviderAuthKind as Kind;
    let saved = match auth.auth_kind {
        Kind::ApiKey { .. } | Kind::BrowserKey { .. } => Some(token),
        Kind::CodexOAuth { .. } => {
            Some(json!({"access_token": token, "account_id": "account"}).to_string())
        }
        Kind::Account(sign_in) if sign_in.key.is_some() => {
            let account_token = match auth.id {
                "github-copilot" => "<github>",
                _ => "<identity>",
            };
            Some(
                json!({
                    "identity_token": account_token, "api_key": token,
                    "api_key_expires_at_unix": i64::MAX
                })
                .to_string(),
            )
        }
        Kind::Account(_) | Kind::XaiOAuth { .. } => {
            Some(json!({"access_token": token}).to_string())
        }
        Kind::OllamaDeviceKey { .. } => {
            OllamaDeviceKey::load_or_create_default(store.as_ref()).unwrap();
            credentials::sign_in_ollama_device(store.as_ref()).unwrap();
            None
        }
        Kind::None | Kind::AwsCli { .. } => None,
        Kind::Command { .. } => panic!("unexpected builtin command login"),
    };
    if let Some(saved) = saved {
        store
            .set_secret(auth.auth_kind.account().unwrap(), &saved)
            .unwrap();
    }
    store
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Short,
    Long,
    Tools,
    Picture,
    Parallel,
    Cut,
    BlockedPrompt,
    StreamError,
    Unauthorized,
    Busy,
    Quota,
    Overflow,
    Unavailable,
    Compact,
    Thinking(ReasoningLevel),
    Priority,
    /// A tool whose schema has `anyOf` beside a type, at the top and below.
    AnyOfTool,
}

fn cases(name: &str, index: usize) -> Vec<(&'static str, Format, Case)> {
    use Case::*;
    let (model, format) = match name {
        "ollama" | "ollama-cloud" => ("gpt-oss:20b", Format::Chat),
        "openai" | "openai-codex" => ("gpt-6.2-astra", Format::Responses),
        "anthropic" => ("claude-sonnet-4-5", Format::Messages),
        "aws-bedrock" => (
            "us.anthropic.claude-sonnet-4-5-20250929-v1:0",
            Format::Messages,
        ),
        "google" => ("gemini-2.5-flash", Format::Gemini),
        "github-copilot" => ("gpt-4.1", Format::Chat),
        "moonshot" => ("kimi-k3", Format::Chat),
        "poolside" => ("laguna-m.1", Format::Chat),
        "openrouter" => ("openai/gpt-5", Format::Chat),
        "kimi-code" => ("k3", Format::Chat),
        "qwen-token-plan" => ("qwen3-coder-plus", Format::Chat),
        "meta" => ("muse-spark-1.2", Format::Chat),
        "opencode" | "opencode-go" => ("kimi-k2.7-code", Format::Chat),
        "minimax" => ("MiniMax-M3", Format::Messages),
        "mistral" => ("mistral-medium-latest", Format::Chat),
        "typesafe" => ("jev-latest", Format::Decision),
        "xai" => ("grok-4.7", Format::Responses),
        _ => panic!("missing provider fixture: {name}"),
    };
    // Priority changes the request model on xAI OAuth, but not with a key.
    let mut cases = vec![Short, Unauthorized];
    if index == 0 || name == "xai" {
        cases.extend([Busy, Quota, Overflow, Unavailable]);
        if name != "typesafe" {
            cases.extend([Long, Tools, Picture, Parallel, Cut, Compact]);
        }
    }
    match name {
        "xai" => cases.push(Priority),
        "google" => cases.push(BlockedPrompt),
        "ollama" if index == 0 => cases.push(StreamError),
        "moonshot" | "kimi-code" => cases.push(AnyOfTool),
        _ => {}
    }
    if matches!(
        name,
        "anthropic"
            | "openai"
            | "google"
            | "kimi-code"
            | "poolside"
            | "minimax"
            | "moonshot"
            | "openrouter"
    ) {
        cases.extend(ReasoningLevel::ALL.map(Thinking));
    }
    let mut rows: Vec<_> = cases
        .into_iter()
        .map(|case| (model, format, case))
        .collect();
    if name == "google" {
        rows.extend(ReasoningLevel::ALL.map(|l| ("gemini-3.1-flash-lite", format, Thinking(l))));
    }
    // These send another level when the catalog lists others for the model.
    if let Some(id) = match name {
        "qwen-token-plan" => Some("qwen3-max"),
        "moonshot" => Some("kimi-k2.7"),
        "kimi-code" => Some("k3.1-pro"),
        "openrouter" => Some("openai/gpt-5.5"),
        _ => None,
    } {
        write_cached_model_metadata_for_tests(
            name,
            id,
            &ModelMetadata {
                supported_reasoning_levels: Some(vec![ReasoningLevel::Low, ReasoningLevel::High]),
                reasoning_capabilities_known: true,
                reasoning_metadata_complete: true,
                ..Default::default()
            },
        );
        rows.extend(ReasoningLevel::ALL.map(|l| (id, format, Thinking(l))));
    }
    if matches!(name, "opencode" | "opencode-go") {
        for (id, npm, adapter) in [
            (model, "openai-compatible", format),
            ("gpt-5", "openai", Format::Responses),
            ("minimax-m3", "anthropic", Format::Messages),
            ("gemini-2.5-flash", "google", Format::Gemini),
        ] {
            write_cached_model_metadata_for_tests(
                name,
                id,
                &ModelMetadata {
                    sdk_package: Some(format!("@ai-sdk/{npm}")),
                    ..Default::default()
                },
            );
            if id != model {
                rows.push((id, adapter, Tools));
            }
        }
    }
    rows
}

async fn turn(
    server: &Server,
    store: &Arc<MemoryCredentialStore>,
    name: &str,
    auth: AuthMode,
    model: &str,
    case: Case,
) -> Option<String> {
    if name == "typesafe" {
        let key = load_api_key_for_mode(auth.auth_kind, store.as_ref()).unwrap();
        let host = crate::provider::provider_descriptor(name).unwrap();
        let model = SystemOneModel::new(
            &host.default_api_base().unwrap().parse().unwrap(),
            model,
            Some(SecretString::new(key)),
        )
        .unwrap()
        .with_limits(host.system_one_limits().unwrap());
        let questions = [Question::noul("done", "Done?", /*criteria*/ None)];
        let result = model
            .decide(
                DecisionRequest::new("Rules", "state", &questions),
                &CancellationToken::new(),
            )
            .await;
        return Some(format!("{result:?}"));
    }
    let level = if let Case::Thinking(level) = case {
        level
    } else {
        ReasoningLevel::Medium
    };
    let mut opts = ProviderBuildOptions::new(name, model, level)
        .unwrap()
        .with_auth(auth.id)
        .unwrap();
    if name == "aws-bedrock" {
        opts = opts.aws_region("us-west-2").unwrap();
    }
    // Tungstenite connects directly, not through the HTTP client.
    if name == "openai-codex" {
        let base = url::Url::parse(super::OPENAI_CODEX_API_BASE).unwrap();
        assert_eq!(base.origin().ascii_serialization(), "https://chatgpt.com");
        let url = format!("http://{}{}", server.addr, base.path());
        opts = opts.endpoint(url.parse().unwrap()).unwrap();
    }
    let source = ApplicationCredentialSource::new(store.clone());
    let provider = build_sdk_provider_with_source(opts, &source).unwrap();
    let messages = history(case);
    let tools = [ToolSpec {
        name: "read".into(),
        description: "Read a line".into(),
        input_schema: json!({"type":"object","properties":{"n":{"type":"integer"}},"required":["n"],"additionalProperties":false}),
    }];
    let any_of_tool = [ToolSpec {
        name: "edit".into(),
        description: "Edit a file".into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "at": {"type": "object", "anyOf": [
                    {"type": "object", "required": ["line"]}, {"required": ["text"]}
                ]},
                "by": {"type": "string", "anyOf": [{"type": "integer"}, {"enum": ["word"]}]}
            },
            "anyOf": [{"type": "object", "required": ["path"]}, {"required": ["at"]}]
        }),
    }];
    let request = ModelRequest {
        messages: &messages,
        tools: if case == Case::AnyOfTool {
            &any_of_tool
        } else if matches!(
            case,
            Case::Tools | Case::Parallel | Case::Long | Case::Compact
        ) {
            &tools
        } else {
            &[]
        },
        cancellation: Default::default(),
        reasoning_level: level,
        prompt_cache_key: if case == Case::Short {
            None
        } else {
            Some("rho:session")
        },
    };
    let mut options = ModelRequestOptions::default();
    if case == Case::Priority {
        options = options.with_service_tier(ServiceTier::Priority);
    }
    if case == Case::Compact {
        let call = provider.native_compact(request, options)?;
        let (output, attempts) = call.await.into_parts();
        let output = output.unwrap();
        return Some(json!({
            "messages": output.messages(), "usage": output.usage(), "attempts": format!("{attempts:?}")
        }).to_string());
    }
    let (tx, mut rx) = provider_event_channel(NonZeroUsize::MIN);
    let call =
        provider.send_turn_stream(request, ProviderTurnContext::new(tx).with_options(options));
    let events = async {
        let mut events = vec![];
        while let Some(event) = rx.recv_stream_event().await {
            events.push(format!("{event:?}"));
        }
        events
    };
    let (result, mut events) = tokio::join!(call, events);
    let result = match result {
        Ok(ModelResponse::Assistant(blocks)) => json!({"assistant":blocks}),
        Err(e) => json!({
            "kind": format!("{:?}",e.kind()), "message": e.message(), "detail": e.diagnostic(),
            "retryable": e.is_retryable(), "retry_after": e.retry_after(), "status": e.http_status()
        }),
    };
    events.push(result.to_string());
    Some(events.join("\n"))
}

fn history(case: Case) -> Vec<Message> {
    let mut messages = vec![
        Message::System("system".into()),
        Message::user_text("hello"),
    ];
    match case {
        Case::Compact => messages.push(Message::assistant_text("world")),
        Case::Long => {
            // Three user turns distinguish both cache marks from the unmarked prefix.
            for n in 1..=2 {
                messages.extend([
                    Message::assistant_text(format!("answer {n}")),
                    Message::user_text(format!("question {n}")),
                ]);
            }
        }
        Case::Tools => {
            messages.push(Message::Assistant(
                [ContentBlock::ToolCall(ToolCall::new(
                    "call_0".into(),
                    "read".into(),
                    json!({"n":1}),
                ))]
                .into(),
            ));
            messages.push(Message::ToolResult(
                ToolResult::new("call_0", ToolResultStatus::Succeeded, "line").into(),
            ));
        }
        Case::Picture => messages.push(Message::User(
            [
                ContentBlock::Text("Look".into()),
                ContentBlock::Image(ImageContent {
                    mime_type: "image/png".into(),
                    data: "iVBORw0KGgo=".into(),
                }),
            ]
            .into(),
        )),
        Case::Short
        | Case::Parallel
        | Case::Cut
        | Case::BlockedPrompt
        | Case::StreamError
        | Case::Unauthorized
        | Case::Busy
        | Case::Quota
        | Case::Overflow
        | Case::Unavailable
        | Case::Thinking(_)
        | Case::Priority
        | Case::AnyOfTool => {}
    }
    messages
}
