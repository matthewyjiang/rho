//! Public controls only. The selected store and the sign-in command stay on the daemon.
use rho_protocol::{SetupChoice, SetupField, SetupInput, SetupKey, SetupKeyInput, SetupKeyScope};
use rho_providers::provider::{key_page, KeyPage, OpenAiCompatibleApi};

pub(super) fn address(base: &str) -> SetupField {
    SetupField::new("address", "Address", SetupInput::address(base))
}

pub(super) fn format(api: OpenAiCompatibleApi) -> SetupField {
    let options = vec![
        SetupChoice::new("chat-completions", "Chat Completions"),
        SetupChoice::new("responses", "Responses"),
    ];
    SetupField::new(
        "api",
        "API format",
        SetupInput::choice(options, api.as_str()),
    )
}

pub(super) fn key(
    state: SetupKey,
    scope: SetupKeyScope,
    provider: &str,
    display: &str,
    optional: bool,
) -> SetupField {
    let in_rust = match provider {
        "google" => Some("https://aistudio.google.com/app/apikey"),
        "meta" => Some("https://dev.meta.ai/"),
        "mistral" => Some("https://console.mistral.ai/api-keys"),
        "ollama-cloud" => Some("https://ollama.com/settings/keys"),
        "opencode" | "opencode-go" => Some("https://opencode.ai/auth"),
        _ => None,
    };
    let page = key_page(provider).or(in_rust.map(|url| KeyPage { url, hint: None }));
    let obtain = match (provider, page) {
        (_, Some(KeyPage { url, hint })) => {
            let hint = hint.unwrap_or("Get a key at");
            format!("{hint} {url}")
        }
        ("anthropic", _) => "Paste a key from your Anthropic Console.".into(),
        ("openai", _) => "Paste a key from the OpenAI API platform.".into(),
        ("aws-bedrock", _) => "Paste an Amazon Bedrock API key.".into(),
        _ if optional => "Ask the server owner if a key is needed.".into(),
        _ => format!("Paste a key from your {display} account."),
    };
    let mut input = SetupKeyInput::new(obtain, state, scope);
    input.url = page.map(|page| page.url.into());
    let mut field = SetupField::new("key", "API key", SetupInput::Key(input));
    field.required = !optional;
    field.help = match state {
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
