---
title: Authentication and models
---

Rho supports several providers with different auth modes. This page covers the concepts shared across all of them. For provider-specific login, logout, environment overrides, and model selection, see the [provider index](/providers/) or the individual [provider pages](#providers).

Provider, model, and auth mode are stored in [configuration](/configuration). Secrets are never stored in config.

```mermaid
flowchart TD
    setup[First-run setup] --> login["/login or rho login"]
    login --> store[OS or file credential store]
    store --> model["/model provider/model"]
    model --> session[Usable session]
    env[Env overrides] --> session
```

## Providers

Rho's implemented providers are:

| Provider | Auth mode | Details |
| --- | --- | --- |
| `openai` | `api-key` | [OpenAI](/providers/openai) |
| `openai-codex` | `codex` | [OpenAI (Codex OAuth)](/providers/openai-codex) |
| `anthropic` | `anthropic-api-key` | [Anthropic](/providers/anthropic) |
| `aws-bedrock` | `aws-login`, `aws-bedrock-api-key` | [AWS Bedrock](/providers/aws-bedrock) |
| `google` | `google-api-key` | [Google Gemini](/providers/google-gemini) |
| `github-copilot` | `github-copilot` | [GitHub Copilot](/providers/github-copilot) |
| `xai` | `xai-api-key`, `xai-oauth` | [SpaceXSI](/providers/xai) |
| `poolside` | `poolside-api-key` | [Poolside](/providers/poolside) |
| `openrouter` | `openrouter-api-key`, `openrouter-oauth` | [OpenRouter](/providers/openrouter) |
| `ollama` | `none`, optional `ollama-api-key` | [Ollama](/providers/ollama) |
| `ollama-cloud` | `ollama-cloud-api-key`, `ollama-cloud-device` | [Ollama Cloud](/providers/ollama-cloud) |
| `moonshot` | `moonshot-api-key` | [Moonshot and Kimi Code](/providers/moonshot-kimi) |
| `kimi-code` | `kimi-oauth` | [Moonshot and Kimi Code](/providers/moonshot-kimi) |
| `qwen-token-plan` | `qwen-token-plan-api-key` | [Qwen Token Plan](/providers/qwen-token-plan) |
| `meta` | `meta-api-key`, `meta-muse` | [Meta](/providers/meta) |
| `minimax` | `minimax-api-key` | [MiniMax](/providers/minimax) |
| `mistral` | `mistral-api-key` | [Mistral AI](/providers/mistral) |
| `opencode-go` | `opencode-go-api-key` | [OpenCode Go](/providers/opencode-go) |
| `opencode` | `opencode-api-key` | [OpenCode Zen](/providers/opencode-zen) |
| `typesafe` | `typesafe-api-key` | [TypeSafe](/providers/typesafe), decision models only |

User-defined OpenAI-compatible hosts use `[providers.custom.<name>]` with `auth = "none"` or `{name}-api-key`. They speak Chat Completions by default, or Responses when `api = "responses"`. Create one from `/login` by choosing **Custom server**, or add the table in config. See [Custom OpenAI-compatible hosts](/providers/openai-compatible).

When `[model]` names a provider with several auth modes but no `auth`, a new conversation starts on the mode you have credentials for. With both, it runs on the account you signed in to, which is often a subscription, rather than on the API key, which usually bills per request. The exception is a model that the provider's list in Rho leaves out, which the account may not serve: that one runs on the key. An [AWS login](/providers/aws-bedrock) is not such an account, since Rho can't tell whether anyone signed in: a Bedrock API key goes first. To always use the key, name it, such as `auth = "xai-api-key"`.

A saved session, or a fork of one, keeps the account it ran on. Until you change one of its settings, a session also moves to another mode when a sign-in or sign-out leaves its own without credentials. A sign-in that expired still counts, so the next request fails and asks you to sign in again; Rho does not fall back to the key. With only `rho login xai-oauth`, for example, a SpaceXSI session runs on `xai-oauth`. An `auth` you set in config, `--auth`, or a retired provider name such as `provider = "xai-oauth"` is used as written, signed in or not. Choosing a model in settings on another provider leaves `auth` unset, so it follows the same rule.

Most providers expose a refreshable API model list after authentication. The [daemon](/daemon) fetches it as soon as you sign in and shares it with every client. Which of those models a client or a session offers depends on the credentials it uses. `/login ollama` stores the local API base and an optional key, then refreshes the model list. Until that login, Rho neither refreshes nor lists Ollama. Custom hosts can run without a key. OpenAI Codex OAuth and SpaceXSI OAuth use static allowlists maintained by Rho, so `/refresh-models` does not fetch them.

## First run

A launch with no conversation model set up opens a full-screen setup instead of a session. That covers a fresh machine, and a `config.toml` that never named a `[model]`, which earlier versions read as OpenAI's `gpt-5.5`. There is no model you chose yet, so the composer, hints, and statusline stay out of the way until you have one. A resumed session that runs on a model of its own, such as one on Claude Code, opens without setup:

```mermaid
flowchart LR
    signin[Sign in to a provider] --> choose[Choose a model]
    choose --> ready[Normal session]
```

```text
rho  v1.26.0

Welcome. Two steps and you are ready to work.

▸ Sign in to a provider
  Choose a model

>

→ Anthropic
  CLIProxyAPI
  ...

  Select provider to login · Type to search · Enter select · Tab complete
  Esc skip setup
```

Each step drives the same picker the matching command opens, so sign-in behaves exactly as `/login` does, including method pickers, the credential-store question, and OAuth. Esc before submission backs out. Once Rho sends a save request, wait for the result. If the connection drops, check your settings before trying again: the daemon may have saved the change. Choosing a model ends setup and hands off to a normal session. If no model is already set, Rho saves your choice under `[model]` in `config.toml` for new sessions and later launches, even if you just chose a credential store. If another session has already saved a model, setup leaves that default alone.

If Rho saves the credential store but cannot read the updated settings, choose **Try again** to reload them and continue signing in. Esc cancels the pending sign-in and keeps the store choice.

Setup opens at whichever step can do something. A launch whose available credentials, stored or from the environment, already list models starts at the model step rather than asking for a login that is done; a launch with no models to offer starts at sign-in. Esc on either step's list leaves setup without choosing a model. A credential store or sign-in you already saved stays in place. Without a saved model, the next launch opens setup again, and a prompt sent meanwhile says no model is set up until you choose one with `/model`. `--model`, or an agent that names its own model, starts a session without setup.

## Signed-out sessions

Outside setup, the session shows whether the active provider resolved to usable credentials.

- **No usable credentials.** The header hints lead with `/login`, in accent rather than dim. The statusline replaces the provider and model with `not signed in · /login`, so the state stays on screen no matter how far the transcript scrolls.
- **A prompt sent while signed out** opens the login picker instead of failing a turn. Your text stays in the composer; press enter once a provider is live to send it.

## Login and provider switching

```mermaid
flowchart TD
    loginCmd["/login"] --> pick[Provider picker]
    pick --> method[Auth method if needed]
    method --> flow[Browser or device code if both]
    flow --> creds[Store credentials]
    creds --> keep[Usually keep current model]
    creds --> bootstrap[If unauthenticated: select default model]
    logoutCmd["/logout"] --> remove[Delete stored credentials]
```

`/login` opens a readable provider picker. Providers with multiple authentication methods open a second picker with prompts such as **API key** and **ChatGPT account**; providers with one method continue directly to that login flow. OAuth profiles that have both a local browser callback and device-code, currently Codex and SpaceXSI, then ask whether to use a browser callback or device-code, even when a browser is available. The default option is browser on a graphical session and device-code when headless. Choose **Custom server** for a new OpenAI-compatible endpoint. Enter the name, address, API format and optional API key together. If the server refuses a key, Rho leaves the form open and the previous settings unchanged. If the server cannot list models, Rho may offer **Save anyway** for a model name you supply. Direct args (`/login openai`, `/login anthropic`, and so on) target a single method. See each [provider page](#providers) for the exact flow.

Interactive logins always show the authorize URL, including when a local browser opened. Headless or remote sessions (SSH, no display, nested harness) skip launching a browser and prefer a device-code flow when the provider has one. In the TUI the URL and any device code stay in the composer, including on first-run setup, so they are visible without the transcript. Press `c` to copy the URL (OSC-52 over SSH), or click **COPY** next to the link. Esc cancels, or goes back when a parent picker is open. `rho login` prints the same URL and code; it selects device-code automatically when no browser can appear, so you do not need `--device-auth` after the fact. `--device-auth` still forces device-code on a graphical session.

Claude Code login is the exception: `/login claude-code` hands the terminal to `claude-agent-acp --cli auth login` and never sees an authorize URL. `/login antigravity`, `/login devin` and `/login kiro` hand it to their CLIs' own sign-ins too, as `rho login antigravity`, `rho login devin` and `rho login kiro` do.

Successful login normally stores credentials only. It does not switch the active provider/model, because provider switching is model-driven through `/model`. If Rho started signed out, it switches automatically only when that login lists the preferred model. Otherwise, choose from the available models in the picker.

`rho --provider NAME` keeps your saved model if it belongs to that provider. Otherwise, for providers with model discovery, Rho uses a fresh cached list or requests one and uses the suggested model only if listed. With no listed preference or a built-in list, the terminal asks you to choose a model from that provider. Esc cancels without saving. For `rho run`, `--prompt`, or redirected input or output, add `--model ID` instead. If your key can use a model but cannot list it, name it directly with `rho --provider NAME --model ID`.

`/logout` opens a provider picker containing providers with stored credentials that can be deleted, plus Ollama whenever `[providers.ollama]` records its login, with or without a key. If an environment override is still present, the provider remains available after deleting the stored credential. When Claude Code is signed in, `/logout` also offers `claude-code` as a separate runtime target.

`rho login <provider-or-auth-profile>` also accepts API-key providers. It asks for the key in an interactive terminal without echoing it; Enter saves, while Esc or Ctrl+C cancels. Login stores credentials without changing the configured model.

`rho login` signs in through the [daemon](/daemon#credentials), starting it when none runs, as `rho run --detach` does ([#1662](https://github.com/matthewyjiang/rho/issues/1662)). The daemon checks an API key with the provider before saving it, refusing one the provider rejects and saving unchecked one it cannot ask about, such as a key that may not list models, and runs an interactive login itself, while `rho login` opens the browser and prints the URL and code. The credential lands in the store the daemon's config selects, and the daemon's running sessions use it from their next prompt, with no restart. Interrupting `rho login` cancels an interactive login the provider has not approved yet; an API key the daemon already received is saved. A daemon `rho login` starts inherits that shell's environment, where a credential variable such as `OPENAI_API_KEY` overrides any saved credential, so `rho login` refuses while its shell sets the auth profile's variable: unset it first. When the running daemon is too old to sign in, `rho login` says to stop it with `rho daemon stop`. Since the daemon saves under its own config, `rho login` does not take `--config`. ACP hosts run this same daemon login in a terminal as `rho acp --login <auth-profile>`, or, when they can open links, run an OAuth login in the daemon from their own sign-in UI; API keys are entered only in a terminal. See [Sign in](/integrations/acp#sign-in).

### Claude Code runtime sign-in

Claude Code is a **runtime**, not a Rho provider. It is separate from the [Anthropic API-key provider](/providers/anthropic). Anthropic does not allow third-party clients to use Claude.ai subscription credentials on their own API stacks, so Rho cannot put a Pro/Max plan on the normal Anthropic provider path. `runtime: claude-cli` is the indirect workaround: run a delegated agent or a [daemon session](/daemon#external-agent-sessions) on Claude Code through the `claude-agent-acp` adapter; Claude Code owns sign-in and plan usage (see [subscription workaround and how to use it](/subagents/claude-cli)). Install `claude-agent-acp` first ([installation](/installation#claude-code-binary-optional)). It bundles the Claude Code CLI, and Rho runs that CLI as `claude-agent-acp --cli`. The sign-in is shared with any other Claude Code install.

- `/login claude-code` (or **Anthropic** → **Claude Code (agent runtime)** in the picker) asks you to confirm, then hands the terminal to `claude-agent-acp --cli auth login --claudeai`. Rho suspends its TUI for that process and resumes when it exits. Cancel the confirmation to stay in Rho. After the handoff, the Claude prompt has no cancel key; stop that process from another terminal or close that prompt if you need to get out.
- Claude Code runs the sign-in UI, stores the subscription credential, and remains the owner of that state. Rho never sees or stores the token and never writes a Rho credential-store entry for it.
- Rho reads signed-in state with bounded `claude-agent-acp --cli auth status` probes for `/info` and `/doctor`. Ownership wording stays explicit (`managed by Claude Code`).
- Sign out with `/logout claude-code` (after an explicit confirmation that this signs out of Claude Code everywhere) or with `claude-agent-acp --cli auth logout` yourself. That is a global Claude Code logout, not a Rho token delete. Rho cannot remove a Claude token from the Rho credential store because it never stored one.
- Bare `/login` lists Claude Code under the Anthropic group next to the Anthropic API key method. Choosing it skips the Rho credential-store chooser entirely.

### Antigravity runtime sign-in

Google Antigravity is a **runtime**, not a Rho provider. Delegated agents with `runtime: antigravity`, and [daemon sessions](/daemon#external-agent-sessions) on Antigravity, run `agy acp`, which needs the `agy` CLI 1.5.0 or later on `PATH` ([installation](/installation#antigravity-cli-optional)).

- `/login antigravity` (or **Google** → **Antigravity (agent runtime)** in the picker) suspends the TUI and runs `agy acp --login`, agy's own Google sign-in. It prints a link and accepts the pasted code or final page address, so it also works over SSH. `rho login antigravity` runs the same command.
- The sign-in is agy's and is shared with the agy CLI. Rho never sees or stores the token and never writes a Rho credential-store entry for it.
- `/doctor` and `/info` run `agy --version` and `agy models` to report the version and sign-in state.
- `/logout antigravity` is not available from Rho. Sign out with `/logout` in agy.
- Bare `/login` lists Antigravity under the Google group next to the Gemini API key method. Choosing it skips the Rho credential-store chooser.

### Devin runtime sign-in

Devin is a **runtime** ([a preview](/subagents/devin)), not a Rho provider. Delegated agents with `runtime: devin`, and [daemon sessions](/daemon#external-agent-sessions) on Devin, run `devin acp --cloud`, which needs the Devin CLI on `PATH`.

- `/login devin` (or **Devin (agent runtime, preview)** in the picker, a row of its own) suspends the TUI and runs `devin auth login`, the Devin CLI's own sign-in. Where no browser can open, as over SSH, Rho adds `--force-manual-token-flow`, so you paste the token the sign-in page shows instead of relying on a localhost redirect. `rho login devin` runs the same command; `--device-auth` asks for the pasted token on a desktop too.
- The sign-in is the Devin CLI's. Rho never sees or stores the token and never writes a Rho credential-store entry for it.
- `/doctor` and `/info` run `devin --version` and `devin auth status` to report the version and sign-in state. A Devin run checks the same status before it starts, and a signed-out one fails with the way to sign in.
- `/logout devin` is not available from Rho. Sign out with `devin auth logout`.

### Kiro runtime sign-in

Kiro is a **runtime** ([a preview](/subagents/kiro)), not a Rho provider. Delegated agents with `runtime: kiro`, and [daemon sessions](/daemon#external-agent-sessions) on Kiro, run `kiro-cli acp`, which needs the Kiro CLI on `PATH`.

- `/login kiro` (or **Kiro (agent runtime, preview)** in the picker, a row of its own) suspends the TUI and runs `kiro-cli login`, which asks how to sign in. `rho login kiro` runs the same command.
- The sign-in is the Kiro CLI's. Rho never sees or stores the token and never writes a Rho credential-store entry for it.
- `/doctor` and `/info` run `kiro-cli --version` and `kiro-cli whoami` to report the version and whether you are signed in, never the account. A run doesn't check first: a signed-out Kiro refuses it before the prompt, and the run says to run `kiro-cli login`.
- `/logout kiro` is not available from Rho. Sign out with `kiro-cli logout`.

## Selecting models

Use `/model provider/model` to switch explicitly, including to another provider:

```text
/model openai/gpt-5.6-sol
/model openai-codex/gpt-5.6-sol
/model anthropic/claude-sonnet-4-5
/model google/gemini-3.1-flash-lite
/model github-copilot/gpt-4.1
/model openrouter/anthropic/claude-sonnet-4
/model ollama/<installed-model>
/model ollama-cloud/<hosted-model>
/model xai/grok-4.7
```

A bare model id works when it uniquely matches the catalog for the active selection rules. Uncataloged bare model ids stay on the current provider as an escape hatch for newly released models.

Refresh a provider list with `/refresh-models` before selecting a newly released model. Codex OAuth and SpaceXSI OAuth stay on static allowlists.

## Where credentials live

```mermaid
flowchart TD
    unset[Backend unset] --> probe[First interactive login probes backends]
    probe --> os[OS credential store preferred]
    probe --> file["File store ~/.rho/credentials"]
    env["RHO_CREDENTIAL_STORE"] --> force[Process override]
    cfg[behavior.credential_store] --> force
```

Rho recommends the native OS credential store. When the credential backend is still unset, the first interactive login for a **normal Rho provider** probes available backends and opens a picker before any secret is saved. Bare `/login` opens the provider group picker first; the store chooser appears only after you pick a normal provider (or run `/login <provider>`). CLI `rho login` asks the same store question on a TTY. If the OS probe fails, you can choose local file storage instead.

`rho login` signs in through the [rho daemon](/daemon#credentials), which writes the credential, so the question offers the stores the daemon can reach rather than the ones your shell can. A daemon started from an SSH login has no session D-Bus, so it cannot reach the Secret Service: the question marks the OS store unavailable and Enter takes the file store. Rho never moves credentials to the file store on its own; until you choose it, sign-ins through that daemon fail with `CredentialStoreUnavailable`. `rho daemon status` and `rho doctor` show which store the daemon uses, what chose it, and why it cannot be reached.

On Linux and the BSDs, Rho does not prompt to unlock the Secret Service keyring when reading credentials. Locked entries are omitted from the list of usable sign-ins. If the selected model needs one, unlock the keyring in your desktop session or explicitly choose the file store and sign in there. Choosing a store does not copy existing credentials. A read the Secret Service does not answer within 2 seconds fails, and reads for the next 30 seconds fail at once rather than wait again.

Interactive startup, including `rho --resume`, prints a notice before its first OS-keyring access. On platforms that prompt for access, check your desktop if it pauses there. File-backed credentials and non-interactive runs do not show the notice.

Local file storage keeps secrets in `~/.rho/credentials/secrets.json` (or under `RHO_HOME`). Rho applies owner-only directory and file permissions on Unix and a protected user-only ACL on Windows. It is not encrypted at rest. Rho never selects it without an explicit login picker answer, CLI command, config value, or environment setting.

```bash
rho credential-store status
rho credential-store probe os
rho credential-store probe file
rho credential-store set os
rho credential-store set file
```

Backends are `os` and `file` only. When no choice has been saved, Rho uses the OS store and does not fall back to a file. `rho credential-store status` prints the saved config policy only: `unset`, `os`, or `file`. `RHO_CREDENTIAL_STORE=os|file` overrides the saved policy for the current process. The policy contains no secrets and is saved in `~/.rho/config.toml` as `behavior.credential_store`.

On macOS, see Apple's [Keychain access prompt](https://support.apple.com/guide/keychain-access/if-youre-asked-for-access-to-your-keychain-kyca1243/mac) documentation when the OS asks whether to allow a credential-store operation.

For normal interactive setup, prefer `/login`. Environment variables are CI/development escape hatches and override stored credentials; each provider page lists the variables it reads. Command-line flags override values loaded from configuration for the current invocation. Pass `--save` with `--provider`, `--model`, `--auth`, or `--reasoning` to make those choices the saved default.

## Model metadata

Rho uses cached model metadata to choose context windows for status display and [auto compaction](/configuration/compaction). The same metadata supplies each model's available [reasoning effort levels](/configuration#reasoning-options), so the TUI can skip unsupported choices without model-name allowlists. Override a window or reasoning list in `~/.rho/models.toml`. A custom OpenAI-compatible host that is not itself in models.dev can set `catalog` to another provider slug and borrow that catalog. See [local model metadata](/configuration#local-model-metadata) and [Custom OpenAI-compatible hosts](/providers/openai-compatible).

For subscription auth modes such as Codex OAuth, SpaceXSI OAuth, and Muse subscription, the statusline still estimates an equivalent API cost from [models.dev](https://models.dev/) pricing (including long-context rate tiers when available). `/info` marks that cost as a subscription. When a model is seen for the first time, Rho refreshes models.dev so newly added providers are not stuck on a stale local snapshot.

For persistent defaults, see [configuration](/configuration). For one-shot prompts, see [automation and CLI](/automation-cli).
