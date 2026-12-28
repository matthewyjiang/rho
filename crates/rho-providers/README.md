# rho-providers

`rho-providers` provides the model provider integrations used by Rho and by
applications built on `rho-sdk`. It includes:

- `build_sdk_provider`, `build_sdk_provider_with_source`, and
  `build_automation_provider` construction helpers
- typed `ProviderBuildOptions`, `ModelError`, and the `CredentialStore` and
  `OsCredentialStore` credential APIs
- the model catalog and provider descriptor table (`provider_runtime` projects each row's runtime)
- provider wire protocols and OAuth login flows
- `set_rho_version`, which lets an embedder identify its application version in
  provider request headers

`build_sdk_provider` takes an explicit credential source. It does not pick an OS
or file store on its own. Embedders typically wrap `OsCredentialStore` (or
another `CredentialStore`) in an application credential adapter and pass that
source in. Prefer `build_sdk_provider_with_source` when you already have
`ProviderBuildOptions`.

Credential backends are `os` (default) and `file`. Parsing accepts `"auto"` as an
alias for `os` only; there is never a silent fallback to file storage.

Provider tasks finish renewing stored sign-ins even if a turn stops waiting;
if you call model discovery or refresh helpers directly, run them in a task
that can finish saving after cancellation and use `CredentialStore::renewal_gate`
around any separate fresh read, token exchange and conditional save.
Keep the returned pinned store for that operation only. Its fresh read can
block while another process renews the same account, so use a blocking worker.
The built-in stores coordinate through file locks in the credential directory
or, for the OS keychain, `~/.rho/keychain-renewals` regardless of `RHO_HOME`.
This requires a shared lock directory and a filesystem that enforces file
locks across all participating processes. Older clients do not take this lock.

At process shutdown, await `auth::finish_renewals()` before dropping the runtime.
It stops new provider renewals permanently. Give it and your own refresh tasks
one shared timeout (`auth::RENEWAL_TIMEOUT` in rho on Linux and macOS), since
a credential store can block even after the network request finishes.

## Providers

The runtime registry includes:

- `openai`
- `openai-codex`
- `anthropic`
- `aws-bedrock`, off until `[providers.aws-bedrock]` is configured: Anthropic
  models over SigV4-signed Bedrock requests
- `github-copilot`
- `xai` and `xai-oauth`
- `moonshot`
- `ollama`
- `ollama-cloud`
- `poolside`
- `openrouter`
- `kimi-code`
- `qwen-token-plan`
- `meta`
- `minimax`
- `mistral`
- `opencode-go`
- `opencode`
- `typesafe`, a decision-model host: it serves the System One API through
  `system_one::SystemOneModel`, not chat

`openai_decisions::OpenAiDecisionsModel` asks OpenAI's Decisions API
(`POST /v1/decisions`) with the `openai` provider's API key.

## Usage

This example builds an OpenAI provider from an explicit OS credential store,
attaches it to an SDK runtime, and makes one completion:

```rust,no_run
use std::sync::Arc;

use rho_providers::{
    auth::provider_credentials::ApplicationCredentialSource, build_sdk_provider,
    OsCredentialStore,
};
use rho_sdk::{ReasoningLevel, Rho, SessionOptions};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let credentials = ApplicationCredentialSource::new(Arc::new(OsCredentialStore));
    let provider =
        build_sdk_provider("openai", "gpt-5.2", ReasoningLevel::Medium, &credentials)?;
    let rho = Rho::builder().provider_shared(provider).build()?;
    let session = rho.session(SessionOptions::default()).await?;
    let outcome = session.complete("Explain this repository in one sentence.").await?;
    println!("{}", outcome.text());
    Ok(())
}
```

Call `set_rho_version` before constructing a provider if requests should report
an embedding application's version instead of the crate version.

## Features

The `bundled-sqlite` feature is enabled by default and builds SQLite with the
crate. Disable default features to link `rusqlite` against a compatible system
SQLite installation instead:

```toml
rho-providers = { version = "0.1", default-features = false }
```

## License

Licensed under MIT AND Apache-2.0.
