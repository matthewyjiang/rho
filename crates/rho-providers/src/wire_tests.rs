//! Regenerate explicitly with RHO_RECORD_WIRE=1 cargo test -p rho-providers --lib provider_wire.
use crate::{
    auth::{
        aws_cli::{register_aws_cli, AwsCliOutput, AwsCliRun, ScriptedCli},
        ollama_device::OllamaDeviceKey,
        provider_credentials::ApplicationCredentialSource,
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
use replies::Reply;
use server::Server;
pub(super) use server::PROXY;

// Covers: the whole contract across provider construction, credential selection,
// wire adapters and SDK interpretation, including each physical request.
// Owner: rho-providers. Isolate process-global AWS, version, proxy and credentials.
#[tokio::test]
async fn provider_wire() {
    let dir = tempfile::tempdir().unwrap();
    if std::env::var_os("RHO_WIRE_CHILD").is_none() {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.env_clear()
            .env("RHO_WIRE_CHILD", "1")
            .env("RHO_HOME", dir.path())
            .env("OLLAMA_DEVICE_KEY_DIR", dir.path())
            .args(["--exact", "tls::wire_tests::provider_wire", "--nocapture"]);
        if std::env::var("RHO_RECORD_WIRE").as_deref() == Ok("1") {
            cmd.env("RHO_RECORD_WIRE", "1");
        }
        let status = cmd.status().unwrap();
        assert!(status.success());
        return;
    }
    crate::set_rho_version("0.0.0").unwrap();
    super::ensure_rustls_ring_provider();
    let _cache = ModelsDevCacheDirGuard::new(dir.path().into());
    crate::model::provider_models::set_provider_models_cache_dir_for_tests(Some(dir.path().into()));
    crate::model::provider_models::write_cached_provider_model_raw_json_for_tests(
        "anthropic",
        "claude-sonnet-4-5",
        "Claude Sonnet 4.5",
        &json!({"thinking":{"supported":true,"types":{"enabled":{"supported":true}}}}),
    )
    .unwrap();
    register_aws_cli(Arc::new(ScriptedCli(|_: &AwsCliRun| {
        Ok(AwsCliOutput::new(Some(0),br#"{"Version":1,"AccessKeyId":"AKIDTEST","SecretAccessKey":"fixture","SessionToken":"<session>"}"#.to_vec(),b""))
    })));
    let server = Server::start().await;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/wire");
    let record = std::env::var_os("RHO_RECORD_WIRE").is_some();
    if record {
        fs::create_dir_all(&root).unwrap();
    }
    for provider in builtin_providers() {
        let name = provider.name;
        let mut transcript = String::new();
        for (index, auth) in provider.auth_modes().enumerate() {
            let source = credentials(auth);
            for (model, format, case) in cases(name, index) {
                let label = format!("{name}/{} {model} {case:?}", auth.id);
                let reply = Reply::new(format, case);
                let (requests, result) = server
                    .record(&reply, turn(&server, &source, name, auth, model, case))
                    .await;
                if case == Case::Compact && result == "unsupported" {
                    continue;
                }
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
        let path = root.join(format!("{name}.txt"));
        let text = transcript.trim_end().to_owned() + "\n";
        if record {
            fs::write(path, text).unwrap();
        } else {
            pretty_assertions::assert_eq!(fs::read_to_string(path).unwrap(), text, "{name}");
        }
    }
    assert_eq!(
        fs::read_dir(root).unwrap().count(),
        builtin_providers().len()
    );
}

fn credentials(auth: AuthMode) -> ApplicationCredentialSource {
    let store = Arc::new(MemoryCredentialStore::default());
    let token = format!("<{}>", auth.id);
    let saved = match auth.auth_kind {
 ProviderAuthKind::ApiKey{..}|ProviderAuthKind::BearerCredential{..}=>Some(token),
 ProviderAuthKind::CodexOAuth{..}=>Some(json!({"access_token":token,"account_id":"account"}).to_string()),
 ProviderAuthKind::GithubCopilotDevice{..}=>Some(json!({
    "github_access_token":"<github>", "copilot_token":token, "copilot_expires_at_unix":i64::MAX
 }).to_string()),
 ProviderAuthKind::MetaOAuth{..}=>Some(json!({
    "identity_token":"<identity>", "api_key":token, "api_key_expires_at_unix":i64::MAX
 }).to_string()),
 ProviderAuthKind::KimiOAuth{..}|ProviderAuthKind::XaiOAuth{..}=>Some(json!({"access_token":token}).to_string()),
 ProviderAuthKind::OllamaDeviceKey{..}=>{OllamaDeviceKey::load_or_create_default(store.as_ref()).unwrap();credentials::sign_in_ollama_device(store.as_ref()).unwrap();None},
 ProviderAuthKind::None|ProviderAuthKind::AwsCli{..}=>None,
 ProviderAuthKind::Command{..}=>panic!("unexpected builtin command login"),
 };
    if let Some(saved) = saved {
        store
            .set_secret(auth.auth_kind.account().unwrap(), &saved)
            .unwrap();
    }
    ApplicationCredentialSource::new(store)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Short,
    Long,
    Tools,
    Picture,
    Parallel,
    Cut,
    Unauthorized,
    Busy,
    Quota,
    Overflow,
    Unavailable,
    Compact,
    Thinking(ReasoningLevel),
    Priority,
}
fn cases(name: &str, index: usize) -> Vec<(&'static str, &'static str, Case)> {
    use Case::*;
    let (model, format) = match name {
        "ollama" | "ollama-cloud" => ("gpt-oss:20b", "chat"),
        "openai" | "openai-codex" => ("gpt-6.2-astra", "responses"),
        "anthropic" => ("claude-sonnet-4-5", "messages"),
        "aws-bedrock" => ("us.anthropic.claude-sonnet-4-5-20250929-v1:0", "messages"),
        "google" => ("gemini-2.5-flash", "gemini"),
        "github-copilot" => ("gpt-4.1", "chat"),
        "moonshot" => ("kimi-k3", "chat"),
        "poolside" => ("laguna-m.1", "chat"),
        "openrouter" => ("openai/gpt-5", "chat"),
        "kimi-code" => ("k3", "chat"),
        "qwen-token-plan" => ("qwen3-coder-plus", "chat"),
        "meta" => ("muse-spark-1.2", "chat"),
        "opencode" | "opencode-go" => ("kimi-k2.7-code", "chat"),
        "minimax" => ("MiniMax-M3", "messages"),
        "mistral" => ("mistral-medium-latest", "chat"),
        "typesafe" => ("jev", "decision"),
        "xai" => ("grok-4.7", "responses"),
        _ => panic!("missing provider fixture: {name}"),
    };
    let mut cases = vec![Short, Unauthorized];
    if index == 0 || name == "xai" {
        cases.extend([Busy, Quota, Overflow, Unavailable]);
        if name != "typesafe" {
            cases.extend([Long, Tools, Picture, Parallel, Cut, Compact]);
        }
    }
    if name == "xai" {
        cases.push(Priority);
    }
    if matches!(name, "anthropic" | "openai" | "google" | "kimi-code") {
        cases.extend(ReasoningLevel::ALL.map(Thinking));
    }
    let mut rows: Vec<_> = cases
        .into_iter()
        .map(|case| (model, format, case))
        .collect();
    if name == "google" {
        rows.extend(ReasoningLevel::ALL.map(|l| ("gemini-3.1-flash-lite", format, Thinking(l))));
    }
    if matches!(name, "opencode" | "opencode-go") {
        for (id, npm, adapter) in [
            (model, "openai-compatible", format),
            ("gpt-5", "openai", "responses"),
            ("minimax-m3", "anthropic", "messages"),
            ("gemini-2.5-flash", "google", "gemini"),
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
    source: &ApplicationCredentialSource,
    name: &str,
    auth: AuthMode,
    model: &str,
    case: Case,
) -> String {
    if name == "typesafe" {
        let model = SystemOneModel::new(
            &crate::provider::TYPESAFE_API_BASE.parse().unwrap(),
            model,
            Some(SecretString::new(format!("<{}>", auth.id))),
        )
        .unwrap();
        let questions = [Question::noul("done", "Done?", None)];
        let result = model
            .decide(
                DecisionRequest::new("Rules", "state", &questions),
                &CancellationToken::new(),
            )
            .await;
        return format!("{result:?}");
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
    if name == "openai-codex" {
        opts = opts
            .endpoint(
                format!("http://{}/backend-api/codex", server.addr)
                    .parse()
                    .unwrap(),
            )
            .unwrap();
    }
    let provider = build_sdk_provider_with_source(opts, source).unwrap();
    let messages = history(case);
    let tools = [ToolSpec {
        name: "read".into(),
        description: "Read a line".into(),
        input_schema: json!({"type":"object","properties":{"n":{"type":"integer"}},"required":["n"],"additionalProperties":false}),
    }];
    let request = ModelRequest {
        messages: &messages,
        tools: if matches!(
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
        let Some(call) = provider.native_compact(request, options) else {
            return "unsupported".into();
        };
        let (output, attempts) = call.await.into_parts();
        let output = output.unwrap();
        return json!({"messages":output.messages(),"usage":output.usage(),"attempts":format!("{attempts:?}")}).to_string();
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
        Err(e) => {
            json!({"kind":format!("{:?}",e.kind()),"message":e.message(),"detail":e.diagnostic(),"retryable":e.is_retryable(),"retry_after":e.retry_after(),"status":e.http_status()})
        }
    };
    events.push(result.to_string());
    events.join("\n")
}
fn history(case: Case) -> Vec<Message> {
    let mut messages = vec![
        Message::System("system".into()),
        Message::user_text("hello"),
    ];
    match case {
        Case::Long | Case::Compact => {
            for n in 1..=5 {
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
        _ => {}
    }
    messages
}
