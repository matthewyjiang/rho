//! Public controls only. The selected store and the sign-in command stay on the daemon.
use rho_protocol::{SetupChoice, SetupField, SetupInput, SetupKey, SetupTarget};
use rho_providers::provider::OpenAiCompatibleApi;

pub(super) fn address(base: &str, help: &str) -> SetupField {
    let mut field = SetupField::new(
        "address",
        "Address",
        SetupInput::Address {
            default: Some(base.into()),
        },
    );
    field.help = Some(help.into());
    field
}

pub(super) fn format(api: OpenAiCompatibleApi) -> SetupField {
    SetupField::new(
        "api",
        "API format",
        SetupInput::Choice {
            options: vec![
                SetupChoice::new("chat-completions", "Chat Completions"),
                SetupChoice::new("responses", "Responses"),
            ],
            default: Some(api.as_str().into()),
        },
    )
}

pub(super) fn key(
    target: &SetupTarget,
    provider: &str,
    display: &str,
    optional: bool,
) -> SetupField {
    let url = match provider {
        "google" => Some("https://aistudio.google.com/app/apikey"),
        "meta" => Some("https://dev.meta.ai/"),
        "minimax" => {
            Some("https://platform.minimax.io/user-center/basic-information/interface-key")
        }
        "mistral" => Some("https://console.mistral.ai/api-keys"),
        "ollama-cloud" => Some("https://ollama.com/settings/keys"),
        "opencode" | "opencode-go" => Some("https://opencode.ai/auth"),
        "poolside" => Some("https://platform.poolside.ai"),
        "qwen-token-plan" => Some("https://home.qwencloud.com/api-keys"),
        _ => None,
    };
    let obtain = match (provider, url) {
        ("qwen-token-plan", Some(url)) => format!("Use your Qwen Token Plan key from {url}"),
        (_, Some(url)) => format!("Get a key at {url}"),
        ("anthropic", _) => "Paste a key from your Anthropic Console.".into(),
        ("openai", _) => "Paste a key from the OpenAI API platform.".into(),
        ("aws-bedrock", _) => "Paste an Amazon Bedrock API key.".into(),
        ("typesafe", _) => "Paste your TypeSafe API key.".into(),
        _ if optional => "Ask the server owner if a key is needed.".into(),
        _ => format!("Paste a key from your {display} account."),
    };
    let mut field = SetupField::new(
        "key",
        "API key",
        SetupInput::Key {
            obtain,
            url: url.map(String::from),
        },
    );
    field.required = !optional && target.key == SetupKey::None;
    field.help = match target.key {
        SetupKey::Environment => {
            Some("Set by an environment variable; can't be changed here.".into())
        }
        SetupKey::Stored if optional => {
            Some("Saved key kept unless you change or clear it.".into())
        }
        SetupKey::Stored => Some("Leave blank to keep the saved key.".into()),
        _ => None,
    };
    field
}
