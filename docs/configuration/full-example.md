---
title: Configuration file example
---

Parent: [Configuration](/configuration).

```toml
[model]
provider = "openai"
model = "gpt-5.6-sol"
auth = "api-key" # or "none", "codex", "anthropic-api-key", "google-api-key", "github-copilot", "xai-api-key", "xai-oauth", "moonshot-api-key", "ollama-api-key", "ollama-cloud-api-key", "ollama-cloud-device", "poolside-api-key", "openrouter-api-key", "openrouter-oauth", "kimi-oauth", "qwen-token-plan-api-key", "meta-api-key", "meta-muse", "minimax-api-key", "mistral-api-key", "opencode-go-api-key", or "opencode-api-key"
reasoning = "medium" # off, minimal, low, medium, high, xhigh, or max
fast_mode = false # faster serving for models that support /fast; bills at a higher rate
favorite_models = []

[model.aliases]
# deep = "anthropic/claude-opus-4-8"
# fast = "gpt-5.6-luna"

[output]
max_output_bytes = 64000

[compaction]
auto_compact = true # set false to opt out
# compact_threshold_percent = 70 # both follow the model's context window while unset
# compact_target_percent = 30

[internal_agents.session-title]
# provider = "openai"
# model = "gpt-5.6-sol"
# auth = "api-key"

[internal_agents.prompt-suggestion]
# provider = "openai" # sees the end of each conversation while suggestions are on
# model = "gpt-5.6-sol"
# auth = "api-key"

[internal_agents.advisor]
# provider = "anthropic"
# model = "claude-fable-5"
# auth = "anthropic-api-key"
# reasoning = "high"

[internal_agents.compaction]
# provider = "openai"
# model = "gpt-5.6-luna"
# auth = "api-key"
# reasoning = "low"

[internal_agents.permission-classifier]
# provider = "openai"
# model = "gpt-5.6-luna"
# auth = "api-key"
# reasoning = "low"

[web_search]
mode = "auto" # auto, backend, or off
backend = "openai" # openai, exa, brave, or firecrawl

[web_search.openai]
connection = "api" # api or codex (fixed ChatGPT endpoint)
# api_base_url = "https://api.openai.com/v1"

[web_search.exa]
connection = "api" # api or mcp; missing API credentials do not switch transports
# api_base_url = "https://api.exa.ai"
# mcp_url = "https://mcp.exa.ai/mcp"

[web_search.brave]
# api_base_url = "https://api.search.brave.com"

[web_search.firecrawl]
# api_base_url = "http://localhost:3002" # omit for Firecrawl Cloud
# Set keys in the environment (FIRECRAWL_API_KEY, EXA_API_KEY, BRAVE_SEARCH_API_KEY), not this file.

# MCP stays inert while this table has no enabled server entries.
# See /integrations/mcp for stdio and Streamable HTTP examples.
[mcp.servers]

# Read-only REST tools from an OpenAPI spec. See /integrations/openapi.
# [openapi.github]
# spec = "https://raw.githubusercontent.com/github/rest-api-description/main/descriptions/api.github.com/api.github.com.json"
# base_url = "https://api.github.com"
# auth = { type = "bearer", token_env = "GITHUB_TOKEN" }

# Pull requests on a GitHub Enterprise host. See /configuration#source-control-forges.
# [forges."ghe.example.com"]
# gh = "gh" # as your terminal finds it, or a path
# Pull requests on any other forge, through an adapter. See /integrations/forge-adapters.
# [forges."git.example.com"]
# command = ["rho-forge-gitea", "--url", "https://git.example.com"]
# env_from_env = { GITEA_TOKEN = "GITEA_TOKEN" } # the adapter's name = yours

[providers.ollama]
base_url = "http://127.0.0.1:11434/v1"

# [providers.aws-bedrock] # turns on AWS Bedrock; `/login aws-bedrock` writes it
# region = "us-west-2" # optional; else AWS_REGION or AWS_DEFAULT_REGION
# profile = "work" # optional AWS CLI profile; else AWS_PROFILE or default

[providers.custom.composer]
base_url = "http://127.0.0.1:8787/v1"
# catalog = "llmgateway" # optional models.dev slug for context, price, and reasoning
# catalog_mode = "model-id" # look up unsplit slug/model ids in models.dev
# edit_tool = "apply_patch" # auto preference: str_replace or apply_patch
# request_compression = "zstd" # or "gzip"; only if the host decodes that request encoding
# auth = { command = ["~/bin/composer-token"] } # prints {"token": "...", "expires_at": "..."}

[codemode]
mode = "on" # "on": natives and codemode declared; "only": tools reached only through codemode

[browser]
# executable = "/usr/bin/google-chrome" # instead of the pinned chrome-headless-shell
unload_idle_after = "5m" # close the browser after this long unused

[behavior]
advisor_mode = false
enable_subagents = true
agent_concurrency = 10 # 1 to 512, or "unlimited"
provider_max_retries = 9 # waits double from 1 second up to 5 minutes; 0 never retries
suggest_next_message = false # true suggests your next message; uses tokens after each reply
workspace_rewind = true # native file-tool checkpoints; restart after changing; false opts out
edit_tool = "auto" # auto, str_replace, or apply_patch
permission_mode = "bypass" # bypass, auto, allow_edits, plan, or supervised
inline_shell = "bash" # bash default on macOS/Linux; powershell on Windows
# credential_store = "os" # or "file"; omit until first /login chooses
# releases = "beta" # the 4.0 beta; set by `rho update --beta`, Stable without it
# trust_project_hooks = true # run projects' .rho/hooks.toml; off until you set it

[prompt_templates]
review = "Review this code for correctness, security, and maintainability."
"explain-tests" = "Explain how these tests cover the expected behavior."
```

That is `~/.rho/config.toml`. Every setting sits in a table grouped by purpose; Rho moves a 2.x key it finds at the top level [into its table at startup](/configuration#upgrading-from-rho-2-x), and [ignores other unknown keys there](/configuration) with a warning.

The interactive TUI keeps its own settings at the top level of `~/.rho/clients/tui.toml`:

```toml
show_reasoning_output = true
zen_mode = false
output_streaming = "live" # live, paragraph, off; /config → Display → Output streaming
max_tool_output_lines = 10
prompt_history_limit = 1000 # 0 disables saving; at most 10000
show_header_hints = true # keyboard hints under the session header; sign-in hints stay while signed out
notifications = true # OSC 9 or bell when a session finishes, fails or needs you while unfocused; off under Herdr
window_title = true # the session's title, after how many sessions need you
editing_mode = "default" # or "vim" for vim-style normal/insert editing in the composer
check_for_updates = true
minimal_mode = false # true keeps the transcript in terminal scrollback; restart to apply
icons = "auto" # auto, nerd, plain: Nerd Font file-type icons before linked paths, off in minimal mode
```

The theme and keybinding chords live in `~/.rho/tui.toml`:

```toml
theme = "terminal" # terminal, a built-in id from /theme, or a custom ~/.rho/themes/<id>.json stem

[keybindings]
search_prompt_history = "ctrl+r"
search_transcript = "ctrl+f"
# reset_conversation = "ctrl+shift+n" # same as /new; unbound by default
open_editor = "ctrl+g"
jump_to_bottom = "ctrl+end"
jump_to_top = "ctrl+home"
previous_message = "alt+pageup"
next_message = "alt+pagedown"
select_card = "alt+o"
toggle_tool_output = "ctrl+o"
cycle_streaming_mode = "alt+s"
toggle_right_panel = "alt+j"
cycle_permission_mode = "alt+m"
toggle_left_panel = "ctrl+t"
narrow_panel = "alt+-"
widen_panel = "alt+="
insert_newline = "ctrl+j"
queue_prompt = "alt+enter" # ctrl+enter always works as a fallback
paste_image = "ctrl+v"
edit_pending_input = "alt+up"
manage_pending_input = "alt+q"
cycle_pinned_model = "ctrl+p"
cycle_pinned_model_back = "ctrl+shift+p"
undo = "ctrl+z"
redo = "ctrl+shift+z" # needs a terminal that reports ctrl+shift
```

Keybindings use `+`-separated modifiers and keys. Supported modifiers are `ctrl`, `alt`, and `shift`; supported named keys include `enter`, `esc`, `tab`, arrow keys, `home`, `end`, `pageup`, `pagedown`, `backspace`, and `delete`. Single-character keys can be used directly. `queue_prompt` queues a message during a model turn (default `alt+enter`); `ctrl+enter` is always accepted as a fallback because some terminals bind `alt+enter` to fullscreen. `undo` and `redo` act on the composer and the side chat prompt. `editing_mode = "vim"` in `clients/tui.toml` turns on [vim mode](/interactive-tui#vim-mode) for the main composer. Keybinding changes take effect when Rho starts.

The full saved file can also include model overrides for reserved internal agents. Each entry under `[internal_agents]` selects the provider, model, and auth used by that role. An internal agent with no entry follows the active conversation selection. `[providers.ollama].base_url` and `[providers.custom.<name>].base_url` set OpenAI-compatible endpoints used for those hosts' chat, model refresh, and health checks. First-run setup does not write `[providers.ollama]`; `/login ollama` stores the API base and an optional key. `[providers.custom.<name>].catalog` optionally borrows a models.dev provider for context, price, and reasoning. Web search API keys are normally stored in the configured credential store rather than config.

Ollama's provider-specific API base uses its own section and does not affect other providers. It appears after `/login ollama` or a hand edit:

```toml
[providers.ollama]
base_url = "http://127.0.0.1:11434/v1"
```

Custom OpenAI-compatible hosts use a name you choose. They speak Chat Completions unless you pick **Responses** under **API format** in `/login`, or set `api = "responses"`. `catalog` is optional and borrows a [models.dev](https://models.dev/) provider for context, price, and reasoning. `catalog_mode = "model-id"` looks up the unsplit `slug/model` id instead and cannot be combined with `catalog`:

```toml
[providers.custom.composer]
base_url = "http://127.0.0.1:8787/v1"

[providers.custom.cliproxyapi]
base_url = "http://127.0.0.1:8317/v1"
catalog = "llmgateway"

[providers.custom.litellm]
base_url = "http://127.0.0.1:4000/v1"
api = "responses"
```

See [Ollama](/providers/ollama) and [Custom OpenAI-compatible hosts](/providers/openai-compatible) for setup, model refresh, and endpoint limits.
