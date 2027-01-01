---
title: OpenAI
---

OpenAI uses API-key auth. For shared concepts such as credential storage and model selection, see [authentication and models](/authentication-and-models).

## At a glance

| Setting | Value |
| --- | --- |
| Provider | `openai` |
| Auth | `api-key` |
| Environment override | `OPENAI_API_KEY` |
| API base | `https://api.openai.com/v1` |
| Model list | Refreshable after authentication |

## Sign in

```text
/login openai
```

`/login openai` opens a masked API-key entry box in the [interactive TUI](/interactive-tui). Credentials are stored in the configured credential store, not in config or transcripts.

## Sign out

```text
/logout openai
```

`/logout openai` deletes the stored OpenAI API key. If an environment override is still present, the provider stays available.

## Environment override

```bash
OPENAI_API_KEY=...
```

Environment variables are CI/development escape hatches and override stored credentials. For normal interactive setup, prefer `/login`.

## Models

OpenAI can refresh its provider model list through `/refresh-models`. Switch to an OpenAI model with:

```text
/model openai/gpt-5.6-sol
```

For a non-interactive run, pass the matching provider, auth mode, and model. These flags also update the persistent default:

```bash
rho --provider openai --auth api-key --model gpt-5.6-sol run "hello"
```

Provide `OPENAI_API_KEY` in the automation environment or log in once through the TUI so Rho can read the stored key.

## Decision models

OpenAI also serves decision models over the [Decisions API](https://developers.openai.com/api/docs/guides/decisions) (`POST /v1/decisions`), which answer typed questions with a probability for each option. Rho can use `gpt-6-luna` there as the [permission screen](/configuration/permissions#decision-models). Pick it under **Decision models** in the screen-model picker, or set it in config:

```toml
[internal_agents.permission-classifier-screen]
provider = "openai"
model = "gpt-6-luna"
auth = "api-key"
kind = "decision"
```

`kind = "decision"` is required: an OpenAI entry without it is asked as a text model. The Decisions API bills input tokens only.

## Persistent reasoning (GPT-6.3 Astra, beta)

The streaming SDK supports [persistent reasoning](https://developers.openai.com/api/docs/guides/persistent-reasoning) on `gpt-6.3-astra`. The model can work toward a goal across tool calls and check a hosted `clock`. This beta can cost much more than fixed-effort reasoning. It is off by default.

Rho sends `reasoning.experimental.persistent.deadline: "24h"` and the clock on every request instead of an effort or effort update. Repeating the setting does **not** renew the deadline. The clock shows up as hosted activity and needs no local tool result. The storeless request includes encrypted reasoning; keep the assistant's provider context so the next request can replay the native items in order.

The limit is **one 24-hour window per user turn**, including queueing, tools, retries and compaction. An earlier server deadline wins. While streaming, the time left in that window replaces the normal 120-second idle timeout. Rho stops even a busy stream at the cutoff. This is a limit, not a guarantee of uninterrupted service: a proxy or provider can disconnect sooner. Expiry is a permanent timeout; send a new message to continue.

In the TUI, `/persistent on` enables it for new prompts in this loaded session. `/persistent off` returns to your usual reasoning effort. `/persistent` toggles it. A change during a turn waits for it to end. Reconnecting to the same loaded session preserves the choice. A new session, child, fork or reload starts off. Switching to an unsupported model clears it. Compaction uses ordinary reasoning and does not reset the clock. A daemon continuation of interrupted work or a background result belongs to the original prompt, not a fresh 24 hours. Rho saves its cutoff separately from replay data, not the setting.

### Optional live check

Only try this if you already have access and accept the cost. Use a build that includes this feature on both client and daemon. Start in an empty workspace with `rho --model openai/gpt-6.3-astra`. To check the **unverified Codex endpoint** separately, use `rho --model openai-codex/gpt-6.3-astra` with your existing Codex login. Do not share credentials or raw request logs.

1. Enter `/persistent on`. Check that the status line shows persistent reasoning. Submit: `Use the hosted clock once, then reply with just the current UTC time. Do not run local tools.`
2. A successful response shows the endpoint accepted the request. Look separately for hosted clock activity. Text claiming a time is not evidence of a clock call. Record the route and any rejection, not account details.
3. Press `Esc` twice to interrupt if needed. Enter `/persistent off` and check that the usual effort returns. Send `Reply only OK` to check ordinary mode.

This short probe does not measure idle survival. That needs a separately timed gap of more than 120 seconds **without incoming frames**, followed by more output on the same connection. Time spent on tools, heartbeats, reconnects or a long total duration does not prove it.

### SDK hosts

Check `rho_providers::providers::openai::supports_persistent_reasoning(&provider.identity())` after resolving credentials and routing. For a single request, `ModelRequestOptions::with_persistent_reasoning()` opts in; `persistent_reasoning()` returns the initial deadline snapshot. For a multi-step turn:

1. Call `rho_sdk::provider::PersistentReasoningTurn::start()` once at user input. Call `ProviderTurnContext::with_persistent_reasoning(turn.clone())` on **every** `send_turn_stream` attempt, including after tool calls, retries, and compaction. The shared handle receives earlier server deadlines during streaming. The separate handle keeps `ModelRequestOptions` copyable.
2. Guard waits outside provider streaming with `turn.expired()` and stop visibly on expiry. Native compaction is a separate maintenance call at normal effort, not a new turn. Retain the handle even if compaction replaces the original messages.
3. Checkpoint `turn.deadline().cutoff()` independently of replay data. Only `PersistentReasoningTurn::resume(saved_cutoff)` for an explicitly active, recoverable turn may reuse that cutoff. Never infer opt-in from history or restore it as a session setting. If the cutoff or continuation cannot be established safely, stop and require new input.

## Notes

- OpenAI API-key requests use the Responses API.
- Context windows come from cached model metadata. Set `usable_context_window` in `~/.rho/models.toml` to raise or cap a model. See [local model metadata](/configuration#local-model-metadata).
