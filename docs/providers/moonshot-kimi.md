---
title: Moonshot and Kimi Code
---

Rho supports Moonshot's OpenAI-compatible Chat Completions API through two explicit provider selections. Neither selection uses the Anthropic Messages API.

## At a glance

### Moonshot

| Setting | Value |
| --- | --- |
| Provider | `moonshot` |
| Auth | `moonshot-api-key` |
| Environment override | `MOONSHOT_API_KEY` |
| API base | `https://api.moonshot.ai/v1` |
| Model list | Refreshable after authentication |

### Kimi Code

| Setting | Value |
| --- | --- |
| Provider | `kimi-code` |
| Auth | `kimi-oauth` |
| Environment override | `KIMI_ACCESS_TOKEN` |
| API base | `https://api.kimi.com/coding/v1` |
| Model list | Refreshable after authentication |

Both providers send requests to `/chat/completions` and fetch models from `/models`. Run `/refresh-models` after signing in to update the model list. Rho uses the context limits the `/models` API returns for your account.

Both send the reasoning level in the top-level `reasoning_effort` field. Available levels come from [models.dev](https://models.dev).

## Moonshot API key

In the interactive TUI, run:

```text
/login moonshot
/model moonshot/<model-id>
```

Rho stores the key in the configured credential store. For CI and development, `MOONSHOT_API_KEY` overrides the stored key. Remove the stored key with `/logout moonshot`.

For automation, select the matching provider and auth mode:

```sh
rho --provider moonshot --auth moonshot-api-key --model <model-id> run "hello"
```

## Kimi Code OAuth

Kimi Code uses the RFC 8628 device authorization flow implemented by [MoonshotAI/kimi-code](https://github.com/MoonshotAI/kimi-code). Run either of these commands:

```text
/login kimi-code
```

```sh
rho login kimi-code
```

Visit the displayed Kimi authorization URL and enter the displayed code if requested. Rho stores the access and refresh tokens in the configured credential store, refreshes expiring tokens, and persists replacements. `KIMI_ACCESS_TOKEN` is a non-persistent CI/development override and cannot be refreshed.

Select a model after login:

```text
/model kimi-code/<model-id>
```

A model's context limit depends on your plan, so Rho fetches your model list before starting a session if its cached list is missing or older than a day. Until a list is fetched, Rho caps context at 256K.

Reasoning can only be turned off for models that list that option, such as K3. According to [Kimi's documentation](https://www.kimi.com/code/docs/en/kimi-code/models.html), K2.8 Preview answers in its place when reasoning is off.

Because Kimi Code is a subscription, `/spend` estimates usage using the matching model's price on Moonshot's API rather than what you are billed. Models not offered on Moonshot's API show no price.

Sending `reasoning_effort` follows Kimi's documentation and has not yet been tested against a live Kimi Code account.

For automation after a prior login or with `KIMI_ACCESS_TOKEN`:

```sh
rho --provider kimi-code --auth kimi-oauth --model <model-id> run "hello"
```

Use `/limits` in the TUI to inspect the weekly and rolling usage windows reported by Kimi Code. Remove stored OAuth tokens with `/logout kimi-code`. An active `KIMI_ACCESS_TOKEN` override remains available after logout.
