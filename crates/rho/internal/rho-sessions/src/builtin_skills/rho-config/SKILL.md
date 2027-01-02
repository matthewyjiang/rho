---
name: rho-config
description: "Configure Rho: config.toml, TUI settings, providers, MCP, hooks, and AGENTS.md."
---

# Rho configuration

Determine what the user wants to change, inspect live state first when helpful, then recommend the simplest mechanism and state when it takes effect.

## Inspect first

- `rho` tool (through `codemode` in a Rho session):
  - `action: "settings"` rereads the saved `config.toml` and returns every setting from the schema, its saved value, and whether the file sets it or uses the default. Omit filters for a short list and file-only tables; pass `category` or `query` for descriptions, allowed values, defaults, `source`, and when changes take effect (`applies`). If `config.toml` fails to load, `settings` returns its errors, so call it after editing `config.toml` to verify your edit. Note: `settings` shows what is saved on disk — this session may still run on older values until each setting's `applies` moment.
  - `action: "info"` and `action: "config"` return what this session is currently running on (provider, model, reasoning, version, and live runtime config).
  - `action: "hooks"` and `action: "agents"` return live hooks and file-backed agent definitions.
- CLI flags and subcommands: `rho <cmd> --help` (`login`, `credential-store`, `mcp`, `model-prompt`, `browser`, `forge`, `plugins`, `machines`, `triggers`, `doctor`).
- Online docs (not installed on disk; fetch with `fetch_content` when online): `https://matthewyjiang.github.io/rho/configuration`.

## Files and `RHO_HOME`

`RHO_HOME` redirects Rho's data root (default `~/.rho`), **except** five `$HOME`-pinned surfaces:
- **Always under `$HOME`:** `~/.rho/AGENTS.md`, `~/.rho/prompts/`, `~/.rho/model-prompts/` (`rho model-prompt edit`), `~/.rho/skills/` & `~/.agents/skills/`, `~/.agents/agents/` & `~/.rho/agents/`.
- **Under `$RHO_HOME`:**
  - `config.toml` — agent settings. Every key must sit inside a table. Most unknown keys are ignored with a warning. Load errors: a likely typo, a wrong value, and an unknown key inside `[providers]`, `[openapi]`, `[internal_agents]`, `[browser]`, `[forges]` or `[runtime_defaults]` (2.x files auto-migrate and keep `config.toml.2x.bak`).
  - `clients/tui.toml` — TUI display settings as top-level keys (`zen_mode`, `show_reasoning_output`, `output_streaming`, `show_header_hints`, `notifications`, `window_title`, `max_tool_output_lines`, `prompt_history_limit`, `editing_mode`, `check_for_updates`, `minimal_mode`, `icons`).
  - `tui.toml` — `theme` (written by `/theme` and `/config`) and hand-edited `[keybindings]`.
  - `hooks.toml` — user lifecycle hooks (`<project>/.rho/hooks.toml` for project hooks).
  - `models.toml` (or `RHO_MODELS_PATH`) — per-model overrides (`usable_context_window`, `supported_reasoning_levels`, `catalog`). Never put these in `config.toml`.
  - Runtime data (do not hand-edit): `credentials/`, `sessions/`, `subagents/`, `usage.sqlite3`, `prompt-history.sqlite3`, `cache/`, `workflows/`, `worktrees/`.

## Precedence and safe changes

Precedence: CLI flags (`--provider`, `--model`, `--auth`, `--reasoning`, `--permission-mode`) > session shortcuts (`/model`, `/permissions`, `/advisor`, `/theme`) > `config.toml` / `clients/tui.toml` > defaults.

- **Interactive TUI (preferred):** `/config` covers current-session options plus **Models**, **Agent**, **Context**, **Tools**, **Git**, **Notifications**, and **Display**, saving through the daemon at once (except Theme, which writes `tui.toml`). `/model` changes the current session only (writes config only on first-run setup); set the default model in `/config` -> Models, `[model]`, or with `--save`.
- **CLI:** `--provider`, `--model`, `--auth`, and `--reasoning` apply to that run only unless you pass **`--save`** (`--permission-mode` is never saved by `--save`). Change the credential store with `rho credential-store set os|file` (hidden in `/config`). `rho --config <path>` works for commands like `rho run`, while daemon-backed commands (TUI, `rho login`, `rho acp`) refuse it — set `RHO_HOME` instead.
- **Hand-editing `config.toml`:** required for file-only tables (`model.aliases`, `model.favorite_models`, `internal_agents` beyond advisor/classifier, `providers`, `mcp`, `openapi`, `browser`, `forges`, `prompt_templates`) and `behavior.credential_store`. The daemon rereads `config.toml` on the next request, session open, or turn. Validate edits by calling `rho(action="settings")` (or `/config` / `rho doctor`) — a broken file blocks new sessions while open sessions keep the last good config.
- **What needs a restart:** `behavior.credential_store` (daemon restart), `clients/tui.toml` `minimal_mode` (TUI restart), and `[keybindings]` in `tui.toml` (TUI restart). All other `clients/tui.toml` keys apply immediately; check `applies` in `rho(action="settings", query=...)` for every other `config.toml` key.
- **Environment:** `RHO_CREDENTIAL_STORE=os|file`, `RHO_MODELS_PATH`, and project trust opt-ins (must be `1`): `RHO_TRUST_PROJECT_AGENTS`, `RHO_TRUST_PROJECT_HOOKS` (or `behavior.trust_project_hooks`), `RHO_TRUST_PROJECT_PLUGINS`, `RHO_TRUST_PROJECT_OPENAPI`. (`RHO_AGENT_CONCURRENCY` is no longer read.)

## Traps and common jobs

- **`AGENTS.md`:** Rho's only instruction filename (`CLAUDE.md` is ignored). `/remember <text>` appends to project `AGENTS.md`; `/remember global <text>` appends to `~/.rho/AGENTS.md`; `/init` creates or updates project `AGENTS.md`. Start `/new`, `/resume`, or restart to reload edited files.
- **Permission mode:** `config.toml` requires `allow_edits` (underscore); `allow-edits` works on CLI and `/permissions` only. `/permissions` updates the current session before its next turn and clears prior approvals.
- **Prompt templates:** `~/.rho/prompts/`, `<project>/.rho/prompts/` (live reload), or `[prompt_templates]` (new/reopened sessions). Invoked as **`/prompt:<name>`** (`$ARGUMENTS`, `$1`..`$n`).
- **MCP servers & secrets:** `[mcp.servers.<id>]` (`transport = "stdio"` or `"streamable_http"`). Never ask the user to paste keys in chat or write secrets into `config.toml`:
  1. Declare `env_from_secret = ["NAME"]` or `headers_from_secret = ["Authorization"]` (or `env_from_env` / `headers_from_env` for login env vars).
  2. Call `request_secret` through `codemode` with a `reason` naming the server and stating it will be stored; your commands get `$VAR` without exposing it to you.
  3. Store it in the same turn: `printf %s "$VAR" | rho mcp secret set <id> <NAME>` (compose headers like `printf 'Bearer %s' "$VAR"`). If declined or unavailable, have the user run `rho mcp secret set <id> <NAME>`.
  4. Call `mcp_reload` through `codemode` to restart changed servers for the next turn.
  Docs: `https://matthewyjiang.github.io/rho/integrations/mcp`.
- **Forges:** `github.com` (`gh`), `gitlab.com` (`glab`), `git.cafe` (`cafe`), `gitea.com` (`tea`), and `codeberg.org` (`tea`) need no config once signed in. Configure `[forges."<host>"]` with `gh = "..."` for GitHub Enterprise or `command = [...]` + `env_from_env` for custom adapters (`rho forge check`; live-reloads). Docs: `https://matthewyjiang.github.io/rho/integrations/forge-adapters`.
- **OpenAPI:** `[openapi.<source>]` exposes GET/HEAD operations via `codemode`/`tool_search` (`auth` uses `*_env`; HTTPS or loopback required with credentials). Project `.rho/openapi.toml` needs `RHO_TRUST_PROJECT_OPENAPI=1` and forbids `auth` and `headers_from_env`. Docs: `https://matthewyjiang.github.io/rho/integrations/openapi`.
- **Providers, hooks, browser, sync:** `[providers.ollama]`, `[providers.aws-bedrock]`, `[providers.cliproxyapi]`, `[providers.custom.<name>]` (`https://matthewyjiang.github.io/rho/providers/openai-compatible`); hooks (`https://matthewyjiang.github.io/rho/hooks`); `[browser]` + `rho browser install`; multi-machine sync via `/machines` or `rho machines` (`https://matthewyjiang.github.io/rho/mesh`).
