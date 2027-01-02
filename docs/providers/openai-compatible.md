---
title: Custom OpenAI-compatible hosts
---

You can point Rho at any local or remote host that speaks OpenAI Chat Completions or the OpenAI Responses API. Add a name and a base URL in config, or create a host from `/login` with **Custom server**. Requests send an `Authorization` header only when you store an API key.

This is not the first-party [OpenAI](/providers/openai) provider. Custom hosts that set `api = "responses"` use the same `{base}/responses` HTTP contract as OpenAI's Responses API (not Codex WebSocket). If you know Codex's `wire_api` setting, that is a different surface; here the key is `api`.

For streamed replies, closing the connection is not a completion signal. Chat Completions hosts must send a nonempty `finish_reason` or `data: [DONE]`. Responses hosts must send `response.completed`, `response.incomplete`, or `response.failed`; `[DONE]` alone does not count. If Rho keeps reporting that the connection ended before the answer was complete, check that your host sends the final event and any proxy forwards it. Rho retries a cut stream rather than using the partial answer or running its tool calls.

## CLIProxyAPI

Select **CLIProxyAPI** on first launch or from `/login`, or run `rho login cliproxyapi` in a terminal. Confirm the API base, choose **Responses** or **Chat Completions**, then enter an optional **inference** key. Rho hides your input. At a new endpoint, leave the key blank for keyless access. If you already have a key for that endpoint, leave it blank to keep it or type a replacement. An environment key takes precedence; unset it before saving a replacement.

Run `/login cliproxyapi` to edit the endpoint or change the key. Cancel before confirming to leave your setup unchanged. `/logout cliproxyapi` deletes the current endpoint's stored key, not its configuration. To stop discovery, remove the table from config and restart Rho.

To configure CLIProxyAPI by hand at `http://127.0.0.1:8317/v1` with Responses, add this table to `~/.rho/config.toml` and restart Rho:

```toml
[providers.cliproxyapi]
```

Without the table, Rho does not probe that address. For a different API base or Chat Completions, use the same table with either or both settings:

```toml
[providers.cliproxyapi]
base_url = "https://gateway.example/team/v1"
api = "chat-completions"
```

Rho counts CLIProxyAPI's prompt cache as lasting one hour, as it does for Claude accounts. If yours is set up otherwise, or signs in to Claude with an API key, [declare the lifetime](#prompt-cache-lifetime).

Use the complete HTTP or HTTPS API base, including any path prefix. Rho appends `/models` for discovery and `/responses` (default, `api = "responses"`) or `/chat/completions` for turns. Use the final URL, not a redirect. Select an advertised ID as-is, for example `/model cliproxyapi/team/pinned/alias`. Use `/refresh-models` to fetch the list again.

Never enter a management key at inference login or put keys in TOML or in the URL. Keys and model lists are specific to the API base, including its path. Changing just the wire API keeps the same key. Changing the base requires a separate login if the new endpoint needs a key.

Already using `[providers.custom.cliproxyapi]`? Keep that table for your existing settings, credentials, environment override and Chat Completions default. The two tables cannot coexist. The new profile does not inherit the custom key or `RHO_CLIPROXYAPI_API_KEY`.

### Optional daemon quota monitoring

On first launch or in `/login cliproxyapi`, the local TUI offers monitoring **after saving inference**. Press `Esc` to skip it and keep any existing monitor, or `Enter` to set it up or change it. You can also run `rho daemon cliproxyapi setup` in an interactive terminal on the daemon machine.

Enter the dashboard address (`https://gateway.example/team/management.html#/quota`) or the full management root (`https://gateway.example/team/v8/management`). Both select the same prefixed root. Rho drops the dashboard fragment. Don't enter just the host, a query, user info or a fragment on an API root. Use HTTPS or a literal loopback address such as `http://127.0.0.1:8317/v8/management`.

Check the displayed destination **before** entering a separate, hidden management key. Press `Enter` to test: Rho reads the v8 credential list to count eligible accounts. It doesn't follow redirects, read quota or save the key during the test. At least one eligible account is required. Review any gaps and press `e` in the TUI (type `enable` in the standalone command) to save. Press `Esc` to cancel before enabling. A failed check leaves inference and any existing monitoring alone.

Only enable this if you trust that service, its credential inventory, upstream connections and quota plugins. The key can have administrative powers. Rho keeps the address and key together in the daemon's configured credential store, not in `config.toml`. It allows local frontends with answer access on the daemon socket to refresh limits for **all current and future eligible accounts**. Paired devices cannot use this command.

If `[providers.cliproxyapi]` is configured at setup, **use the management service for that proxy**. Setup associates it with the current inference base, including the path. Rho cannot verify that two independent addresses belong together. Paired frontends with answer access that can use the daemon's models there can [read and refresh](../protocol.md#provider-limits) anonymous quota for all those accounts. This requires a selectable model in the daemon's list, not a separate sign-in. Removing a saved key alone doesn't revoke access if models remain selectable without it. Revoke the device to end its access.

Earlier setups and setups without this profile stay local-only. To associate one, forget it and set it up again. Removing or changing the inference base hides the monitor from devices; restoring the same base with selectable models restores access. A custom host named `cliproxyapi` does not count.

Open `/limits` or `/usage` to refresh **CLIProxyAPI**. Each refresh lists credentials. For each eligible, enabled, signed-in account, Rho asks the advertised v8 quota plugin first. If the service lists Claude or Codex without a plugin, Rho asks it to read usage directly from Anthropic or ChatGPT. Rho never tries a second route after a failed request. Ambiguous indices and unsupported accounts are skipped. Rho never falls back to the generic v0 quota route, which can change credentials. Account numbers only distinguish entries within this reading. A missing percentage is unknown, not zero. A partial result can include unavailable accounts or skipped work after throttling or a size or time limit. No background polling or account history is kept.

The two built-in reads use the v8 `requests/api-call` route with fixed usage URLs. The proxy supplies authorization and may follow redirects. Keep its credential mappings stable during refresh: the proxy looks up the current login by index, not by the earlier inventory row. Rho does not ask it to refresh tokens, change accounts, check profiles or spend reset credits. The built-ins show plan windows (including weekly Fable when reported), not every dashboard balance or model-specific limit. Other providers need an advertised quota plugin.

For Claude, the monitor can [estimate relative capacity](../protocol.md#provider-limits) from plan details saved by the proxy. These can be missing or outdated. Weekly Fable usage counts toward the general weekly limit. If a client shows an account average when plan details are missing, it counts each reporting account equally, not by plan size.

The daemon keeps the last usable reading in memory, including partial results. Reopening Limits can show that reading and its original time without contacting the proxy. A failed refresh can leave the cached reading in place. A new reading replaces it entirely, even when the proxy confirms there are no accounts. Restarting the daemon, replacing the monitor or forgetting it starts fresh.

The local `/limits` view counts skipped entries by reason. Rho shows recognized provider and window names locally and uses numbers when it cannot identify them or the names would exceed the window size limit. It never guesses a window from its reset time.

For a certificate error, check the hostname, validity, complete server chain and issuing CA trust on the daemon machine. For connection failures, check the address, port, service and network from that machine. If setup succeeds but the first refresh fails, check the daemon's access to its credential store, the final management address, and certificate trust on the daemon machine. For access denials, check the dedicated management key and the server's access rules. Paired devices still see anonymous results without these local diagnostics.

If credential cleanup fails, Rho keeps the affected credential references in `cliproxyapi-monitor.pending` in the daemon's Rho home. Check that the credential store is available. If the file is damaged, restore it from a matching backup before trying again. Deleting it can leave credentials behind.

Changing inference hosts, signing in or logging out does **not** change this monitor. Run `rho daemon cliproxyapi forget` to disable it and delete the management credential. To change the service or key, forget it first, then run setup again.

## Define a host

The fastest path is `/login` in the [interactive TUI](/interactive-tui). Choose **Custom server**. Enter a name and the API address, including `/v1` if your server uses it. Use `Tab` or the arrow keys to move between fields. On **API format**, use `Left` or `Right` to choose **Chat Completions** or **Responses**. Enter a key if needed, then choose **Save and connect**. Rho requests the model list, not a test reply.

Entering an existing name opens its saved settings for review. A path-only edit keeps the saved key unless you replace it or choose **Clear key**. Changing the host or port requires a fresh key; leaving the field blank removes the old key when you save. This also applies to a local Ollama server. Environment credentials are managed outside the form.

You can also edit `~/.rho/config.toml`. The table key is the provider name used in `/model`.

```toml
[providers.custom.vllm]
base_url = "http://127.0.0.1:8000/v1"
edit_tool = "apply_patch"
```

`edit_tool` is optional. It sets the format that `[behavior].edit_tool = "auto"` uses for this provider. Choose `str_replace` or `apply_patch`. Without it, `auto` uses `str_replace`. A pinned global edit tool still wins.

A mixed proxy that is not itself in [models.dev](https://models.dev/) can borrow another catalog for context windows, prices, and reasoning lists. Set `catalog` to that models.dev provider slug. Model ids must match the borrowed catalog (`gpt-5.6-sol`, not `openai/gpt-5.6-sol`):

```toml
[providers.custom.cliproxyapi]
base_url = "http://127.0.0.1:8317/v1"
catalog = "llmgateway"
```

`llmgateway` is a mixed models.dev catalog with bare model ids. `openrouter` only matches if the host uses OpenRouter-style `owner/model` ids. `openai-codex` borrows Rho's Codex catalog, including built-in window overrides. Requests still go to the custom host; only metadata is borrowed. For one model that should use a different slug, set `catalog` on that row in `~/.rho/models.toml`. See [local model metadata](/configuration#local-model-metadata).

If the host already pushes `provider/model` ids (`anthropic/claude-sonnet-4-5`), set `catalog_mode = "model-id"` instead of a borrowed slug. Rho looks the unsplit id up in models.dev (`foo/bar/baz` stays one catalog id). When no models.dev provider serves that id under its slug, Rho uses the canonical model entry instead, which has limits and modalities but no prices; see [Local model metadata](/configuration#local-model-metadata). A host cannot set both `catalog` and `catalog_mode = "model-id"`. A bare id with no slash misses catalog metadata and inserts a transcript notice. Per-model `catalog` in `models.toml` still wins. Run `/refresh-models` to redownload that snapshot on demand.

Keep the `/v1` suffix. Rho appends `/models` for discovery. Agent turns append `/chat/completions` by default, or `/responses` when `api = "responses"`. The URL must use `http` or `https` and cannot contain credentials, a query, or a fragment.

Chat Completions is the default so existing hosts keep working. To speak Responses instead, pick **Responses** under **API format** in `/login`, or set `api` in config:

```toml
[providers.custom.litellm]
base_url = "http://127.0.0.1:4000/v1"
api = "responses"
```

`api` accepts `"chat-completions"` (default, omitted on save) or `"responses"`. Restart Rho after you hand-edit this table, including `api`, `base_url`, or `edit_tool`. Creating or re-creating a host through `/login` applies immediately and writes `api` to the **Custom** row you pick. Hand-editing only `base_url` keeps previously saved `api` and `edit_tool` values.

Names must be lowercase letters, digits, and hyphens, start with a letter, and must not match a built-in provider.

### Request compression

Long conversations resend the whole transcript every turn. If the host decodes compressed request bodies, set `request_compression` so JSON requests of 16 KiB or more go out as `"zstd"` or `"gzip"` (sent only when that makes them smaller):

```toml
[providers.custom.cliproxyapi]
base_url = "http://node0:8317/v1"
api = "responses"
request_compression = "zstd"
```

This is your claim about the host, and Rho does not check it: a host that cannot decode the body rejects every large turn. Rho also does not retry a rejected turn as plain JSON. Stock CLIProxyAPI decodes `zstd` (not `gzip`) on `/responses` and `/chat/completions`. Leave the setting unset for hosts on the same machine or LAN, where compressing costs more time than it saves. See [request compression](/providers/request-compression).

### Prompt cache lifetime

Set `prompt_cache_ttl` to how long the host keeps a prompt cached after its last use, for a custom host or CLIProxyAPI:

```toml
[providers.custom.litellm]
base_url = "http://127.0.0.1:4000/v1"
prompt_cache_ttl = "1h"
```

Rho uses it to keep the cache warm and to compact [quiet sessions](/configuration/compaction#quiet-sessions) in time. Without it, Rho assumes 5 minutes for a custom host and compacts no quiet session there. Hosts named `cliproxyapi` count as one hour.

## Authentication

Custom hosts default to `auth = "none"` and send no `Authorization` header. If the host requires a key, store one with `/login <name>` or during onboarding. That selects `{name}-api-key` and sends `Authorization: Bearer <key>`. Restart keeps a keyed profile. Startup only promotes leftover `none` when a key is stored; it does not write `none` over a keyed profile. Internal agents, such as Auto's classifier, also use the stored key where their `auth` is `none`, at each run; to run them keyless, delete the key with `/logout <name>`. Secrets stay in the credential store, not in config.

```toml
[model]
provider = "vllm"
model = "qwen2.5-coder"
auth = "none"
```

With a stored key:

```toml
[model]
provider = "vllm"
model = "qwen2.5-coder"
auth = "vllm-api-key"
```

Leave the `/login` key field blank to keep a stored or env-supplied key, or to run keyless when none is set. `/logout <name>` deletes a stored key. The CI/development override is `RHO_<NAME>_API_KEY`, with the provider name uppercased and hyphens turned into underscores (`RHO_VLLM_API_KEY`). The override applies to hosts defined in `config.toml`; Rho also strips those names from agent command environments so a tool cannot read them.

### Credential command

A host whose credential expires, such as a gateway that takes a short-lived token, can name a program that prints it, the way git's credential helpers and kubectl's exec plugins work:

```toml
[providers.custom.gateway]
base_url = "https://gateway.example/v1"
auth = { command = ["~/bin/gateway-token", "--audience", "inference"] }
```

The command prints one JSON object on standard output, a bearer token with an optional RFC 3339 expiry:

```json
{"token": "eyJhbGciOi...", "expires_at": "2026-12-23T18:00:00Z"}
```

The token is sent as `Authorization: Bearer <token>`.

- **Where it can be set.** Only in `~/.rho/config.toml`. Providers can't be set from a project's `.rho/` folder, a repository's files or a plugin, so Rho only runs programs you named yourself.
- **How it runs.** Rho runs it the way it runs a [forge adapter](/integrations/forge-adapters): the program and its arguments with no shell, with the base environment (`PATH`, `HOME`, locale) of your login shell and nothing else, from your home folder, with empty input. The program is an absolute path, a path from your home (`~/bin/token`), or a name on your login shell's `PATH`, so a daemon started with a shorter `PATH` finds the same program your terminal does. After 30 seconds, or 64 KiB of output, Rho stops it and everything it started. It can't prompt you, so sign in to whatever it reads from beforehand.
- **When it runs.** Before the first request that needs a credential, and again 30 seconds before `expires_at`. Without `expires_at`, the token is kept until the host refuses it. A `401` runs the command once more and retries the request once. Requests that need a token while the command runs wait for that run and share its result: when it fails or hangs, they all fail together, and the next request runs it again. The token is kept only in the memory of the Rho process that sends requests (the daemon's, when one serves the session) and is shared by its sessions. Changing `command` or `base_url` drops it.
- **Where it goes.** Only to `base_url`'s host, for turns and for `/models`. A redirect to another host is followed without the token, as with an API key.
- **What sees it.** Rho never offers the command to the model as a tool, and never writes what it printed to transcripts, events, logs or session files or puts it in an agent command's environment. When the command fails, the turn's error says why: its program and how it ended, never what it printed on either stream.

A host with `auth.command` has a single auth profile, `{name}-command`, chosen for you. `/login` and `/logout` have nothing to store for it. Restart Rho after you add, change or remove `auth`.

## Use it

After a restart, or immediately after `/login` onboarding, Rho fetches `/v1/models` in the background for each custom host so the picker can fill in. You can also refresh by hand with `/refresh-models` if the host was down at startup.

```text
/model vllm/qwen2.5-coder
```

## Models

Rho fetches `/v1/models` in the background at startup for every custom host so the picker can fill in. A down host is skipped so startup still succeeds; refresh later with `/refresh-models` once it is up. `rho run` and `rho acp` wait only for the host the session uses, and only when its cached list is over a day old or lacks the selected model; in ACP, a host that answers late shows up in the model picker of the next session. Opening `/model` before the fetch lands can show a stale or empty custom list. The host must support tool calls if you want a coding agent. Proxies such as CLIProxyAPI, and many local servers, omit tool-call ids, use sparse indexes, or skip `{}` for zero-argument tools. Rho fills those in so the tool loop can continue. First-party OpenAI-compatible providers stay strict.

Rho sends `reasoning_effort` on each turn. Shift+Tab cycles the level, and `/config` → **Models** → **Reasoning** sets it. With a borrowed `catalog`, the picker offers only the levels that catalog lists, so Off appears only when the catalog advertises a way to turn reasoning off. This applies to Responses hosts too; a saved Off moves to the lowest listed level. Without catalog metadata, Rho sends the selected level as is, including `"none"` for Off. Hosts that do not accept that field may reject the request; borrow a catalog or pin levels in `~/.rho/models.toml` if you need a smaller set.

Reasoning text a model streams is sent back on later tool-loop turns under the same field it arrived in (for example `reasoning_content` or `reasoning`), so strict hosts accept the history.

Chat Completions hosts do not get `prompt_cache_key`. Strict hosts such as Groq reject any field they do not declare. Responses hosts (`api = "responses"`) get the session's `prompt_cache_key`, because it is part of that request shape, so a proxy that pins prompt cache by that key should use Responses.

Responses hosts reuse OpenAI's Responses request shape, including `reasoning` when catalog metadata supplies it. Borrow a catalog with `catalog` or `catalog_mode` if you want models.dev reasoning lists and windows; unknown models may omit `reasoning.effort`. Rho does not inject OpenAI hosted `web_search` on custom hosts. Native `/responses/compact` is attempted when the session compact path asks for it; hosts that 404 fall back to summary compaction.

## Automation

```bash
rho --provider vllm --model vllm/qwen2.5-coder run "review this project"
```
