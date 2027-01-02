---
title: Configuration
---

Rho keeps agent settings in `~/.rho/config.toml` by default. The interactive TUI reads two more files of its own: `~/.rho/clients/tui.toml` for its display and composer settings, and `~/.rho/tui.toml` for the theme and keybindings. `RHO_HOME` moves all three. Where `clients/tui.toml` doesn't exist, `tui.toml` holds the display and composer settings too, and Rho saves them there.

Change day-to-day settings from the TUI with `/config`, `/model`, `/login`, and the other commands below. Use this page for the file layout, CLI overrides, and keys that do not have their own page. A complete sample is in [Configuration file example](/configuration/full-example).

Secrets are never stored in config. See [authentication and models](/authentication-and-models).

Rho ignores unknown keys, such as those from a newer version, leaves them in the file, and warns you on startup. Three things are still errors: an invalid value for a known key, a key that looks like a typo of a known one, and an unknown key inside a hand-written table such as `[providers]`, `[openapi]` or `[internal_agents]`. Rho reports every error in a file at once, with its place and the limit. Rho 2.x clamped some values. Rho 3 does not.

## Upgrading from Rho 2.x

Rho 2.x kept every setting in `config.toml`. Rho 3 splits them across three [files](#file-layout). When Rho 3 starts and finds 2.x keys, it moves them and prints what it moved. The next TUI you open shows that summary once.

If `config.toml` links to a file in a read-only folder, such as the Nix store, Rho cannot move the keys there. It then uses the file's settings without saving them, and says so at every start. To stop that, change the keys below in the source of that file yourself. If you edit the file but leave 2.x keys in it, run `rho daemon stop` afterwards: a running daemon only knows the 2.x file it started with.

| 2.x key | Rho 3 location |
| --- | --- |
| Every `[display]` key except `theme` and `cache_miss_notices` | Top level of `clients/tui.toml` |
| Top-level `zen_mode`, `show_reasoning_output`, `max_tool_output_lines`, `check_for_updates` | Top level of `clients/tui.toml` |
| `behavior.check_for_updates`, `keybindings.editing_mode` | Top level of `clients/tui.toml` |
| `display.theme`, `[keybindings]` chords | `tui.toml` |
| `provider`, `model`, `auth`, `reasoning` or `reasoning_effort`, `fast_mode`, `favorite_models` | `[model]` |
| `permission_mode`, `enable_subagents`, `inline_shell` | `[behavior]` |
| `auto_compact`, `compact_threshold_percent`, `compact_target_percent` | `[compaction]` |
| `max_output_bytes` | `[output]` |
| `[title]`, `title_provider`, `title_model`, `title_auth` | `[internal_agents.session-title]` |
| `web_search_*_api_key`, `web_search.*_api_key` | The [credential store](/authentication-and-models#where-credentials-live) |
| `web_search.hosted`, `web_search.provider`, `web_search_provider` | `web_search.mode` and `web_search.backend` |
| `edit_tool = "hashline"`, in `[behavior]` or a custom provider | `edit_tool = "str_replace"` |
| `behavior.experimental_workspace_rewind`, `display.cache_miss_notices` | Removed |

- Rho first backs up each file it rewrites as `<name>.2x.bak`, or `<name>.2x.bak.1` and so on if a backup exists. A backup keeps any plaintext web-search keys, so delete it once the upgrade looks right. While Rho cannot write `config.toml`, a backup you deleted comes back at the next start.
- `hosted = true` with `provider = "disabled"` becomes `mode = "off"`.
- A value already set in `tui.toml` or `clients/tui.toml` wins.
- Comments and key order stay for keys that do not move.
- A key neither version knows stays put, and Rho warns you about it, or stops if it looks like a typo of a known one.

## File layout

Every agent setting in `config.toml` lives in a table. [Configuration file example](/configuration/full-example) has them all:

```toml
[model]
provider = "openai"
model = "gpt-5.6-sol"
reasoning = "medium"

[behavior]
permission_mode = "supervised"
edit_tool = "auto"

[compaction]
auto_compact = true

[output]
max_output_bytes = 64000

[web_search]
mode = "auto"
```

The conversation model has no default. Until `[model]` names both a `provider` and a `model`, or an `@alias` that names its provider, Rho has no model to run: a session or `rho run` that would use it stops with an error saying how to set one up. A table naming only one of them still loads, and is unset the same way. An agent, `--model`, or a client that names a whole model runs without it. The interactive TUI opens its [setup](/authentication-and-models#first-run) until one is chosen, and saves the model chosen there.

The TUI's own settings sit at the top level of `~/.rho/clients/tui.toml`:

```toml
zen_mode = false
show_reasoning_output = true
output_streaming = "live"
show_header_hints = true
notifications = true
window_title = true
max_tool_output_lines = 10
prompt_history_limit = 1000
editing_mode = "default"
check_for_updates = true
minimal_mode = false
icons = "auto"
```

`~/.rho/tui.toml` holds the theme and keybindings. Restart the TUI after you edit it:

```toml
theme = "terminal"

[keybindings]
cycle_permission_mode = "alt+m"
```

`/config` and `--save` rewrite only what you changed and keep your comments and formatting. A save that would leave the file invalid writes nothing.

If someone else changes `config.toml` while Rho saves it, both changes stay. If both changed the same setting, or one removed a table the other changed, theirs stays: Rho saves nothing and names that setting or table. An editor that writes into the open file, rather than replacing it, can still lose what it writes at the very moment Rho saves. Linux and macOS can swap the two files in one step. On Windows, and on a file system that cannot, such as some network disks, an edit saved in that moment can be lost too.

If `config.toml` is a link, as in a dotfiles folder, Rho changes the file it points to and keeps the link. Rho has to be able to write in that file's folder: in a read-only one, such as the Nix store, a save fails with an error that names the file.

When another program has just changed `config.toml`, Rho uses the new settings once the file has stayed the same for a quarter of a second, so it does not take a half-saved file as your settings. If the edit removed a `permission_mode` stricter than Bypass, a Rho process that had read the file before waits two seconds instead. If the file is still changing two seconds after that, new sessions and `rho run` stop with an error that names it.

If `Alt+M` needs to check whether Auto has a classifier while the file is being saved, Rho leaves the mode unchanged and tells you to try again. When you leave Auto, Rho waits for the save so `/new` can tell whether you changed the default before or after you chose the new mode.

A program that stops halfway through a save for longer than this wait, usually a quarter of a second, can still be read too early. A slow command writing to the file can do that. A Rho process that starts has not read the file before and cannot tell whether a `permission_mode` is missing. So if the file sets none and was saved less than two seconds ago, Rho waits until it has been left alone for two seconds. To start without that wait, set `permission_mode`, also if it is `bypass`.

If the file changes during those two seconds, Rho then needs only a quarter of a second without a change. If it does not get one, it stops with the error above. So a save that takes longer than two seconds in all can still make Rho start in Bypass. So can a program that deletes `config.toml` and takes longer than a quarter of a second to write the new one.

## Common settings

| Goal | Where |
| --- | --- |
| Provider, model, reasoning | `[model]`, `/model`, or `/config` → **Models** |
| Provider retries | [Behavior](#behavior) |
| Theme, zen, reasoning display, output streaming | `~/.rho/tui.toml` (theme), `~/.rho/clients/tui.toml`, or `/config` → **Display**. See [Theme](/interactive-tui/theme), [Transcript display](/interactive-tui/transcript), and [Text streaming](/interactive-tui#text-streaming) |
| Permission mode | [Permission modes](/configuration/permissions) |
| Concurrent agents, subagents, session depth, rewind | [Behavior](#behavior) |
| Where session worktrees start | [Git](#git) |
| Pull requests on GitHub Enterprise, Gitea, GitLab and other forges | [Source control forges](#source-control-forges) |
| Questionnaire timeout | [Questionnaire timeout](#questionnaire-timeout) |
| Push notification grace period | [Push notifications](#push-notifications) |
| Prompt templates | [Prompt templates](#prompt-templates) |
| Project and global instructions | [AGENTS.md](#project-and-global-instructions), `/init`, and `/remember [global] <text>` |
| Model-scoped system instructions | [Model prompts](/configuration/model-prompts) |
| Web search | [Web search](/configuration/web-search) |
| SpaceXSI image generation | [SpaceXSI](/providers/xai#notes) |
| Edit tool | [Edit tool](#edit-tool) |
| MCP servers | `[mcp.servers]`. Inspect with `/mcp` or `rho mcp list`. See [Model Context Protocol](/integrations/mcp) |
| OpenAPI sources | `[openapi.<source>]`. See [OpenAPI](/integrations/openapi) |
| Auto compaction | [Auto compaction](/configuration/compaction) |
| Per-model context or reasoning | [Local model metadata](#local-model-metadata) |
| Model aliases | [Model aliases](#model-aliases) |
| Internal agent models | [Internal agent models](#internal-agent-models) |
| Keybindings | `[keybindings]` in `~/.rho/tui.toml`. Restart required |
| Update checks | [Update checks](#update-checks) |

## Changing settings

`/config` saves settings through the [daemon](/daemon#configuration-changes), and every open client sees the change. On a machine that [syncs settings](/mesh#syncing-settings-from-the-terminal), a line above them says whether a change applies to all machines or only this one. The root page starts with the current session's model, reasoning, fast mode, and permission mode, then lists these categories:

| Category | Contains |
| --- | --- |
| Models | Default model, reasoning, and fast mode for new sessions |
| Agent | Permission mode, Auto classifier, advisor, delegation, concurrent agents, questionnaire timeout, workspace rewind, cache warming |
| Context | Auto compaction and max output bytes |
| Tools | Inline shell, edit tool, codemode, web search, SpaceXSI image generation |
| Git | Where session worktrees start |
| Notifications | How long a request waits before its push notification goes |
| Display | The TUI's own settings in `clients/tui.toml`: zen mode, reasoning display, output streaming, header hints, notifications, window title, collapsed tool-output lines, prompt history, editing mode, update check |

A change the daemon refuses shows why under the list, and nothing is saved.

The theme and **Clear prompt history** at the bottom are this machine's TUI's own. To pick the credential store, run `rho credential-store set` ([Credential store](/authentication-and-models#where-credentials-live)).

If a hand edit breaks the file, the TUI shows the error, and `/config` says so when you open it. Open sessions keep the last good settings, and new sessions fail to open until you fix it.

When a change applies:

- Immediately: the Display settings, and concurrent agents.
- From the next turn of each loaded session: advisor mode, the advisor model and reasoning, auto compaction, and the codemode mode.
- New sessions: everything else, including the default model, permission mode, edit tool, and web search. `/model`, `/permissions`, and `/fast` change the current session.
- Restart: hand edits to `tui.toml`, the keybindings and the theme. `/theme` applies and saves a theme at once.

`/advisor` turns the advisor on or off, and `/advisor model` picks its model. See [Advisor mode](/configuration/advisor-mode).

`show_header_hints` controls the keyboard hint block under the session header. It defaults to on. Turning it off hides the shortcut list; a signed-out session still shows its `/login` hints.

`notifications` defaults to on. While the terminal is unfocused, Rho notifies when a session needs you, for an approval, a question or something new that waits on its [surfaces](/tools-workspace#surfaces), and when its turn finishes or fails, naming the session by its title, or by its folder until it has one. That is the open session and [every other one](/interactive-tui/activity#other-sessions) the daemon runs; for another session, a finished turn notifies only if you prompted it and nothing on its surfaces waits for you. A turn you stop sends none, and queued messages notify once, when Rho waits for you again. With several Rho terminals open, one notifies, the one that shows the session if there is one, and none does while you look at any of them. A `--no-save` terminal notifies of its own session only, and looking at it does not quiet the others about theirs. iTerm2, WezTerm, Ghostty, and kitty get an OSC 9 desktop notification. Other terminals, and anything inside tmux or screen, get a terminal bell. Rho only knows the terminal is unfocused if it reports focus changes; in tmux, set `focus-events on`. Under [Herdr](/integrations/herdr) Rho sends none, because Herdr shows pane state itself.

`window_title` defaults to on. Rho names the terminal window after the session, with the number of sessions that need you in front, as `(2) Fix login`. On exit the window gets its own title back, in terminals that keep it. The Linux console gets none.

Separately from `notifications`, Rho reports its state to terminals that support the [Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status) (OSC 7501), such as Ghostty, so tabs and agent dashboards can show it:

| State | When |
| --- | --- |
| `working` | A turn is running |
| `blocked` | An approval or questionnaire waits for you, or no provider is signed in |
| `done` | A turn finished |
| `error` | A turn failed and was not retried |
| `idle` | Rho started, or you interrupted or cancelled the turn |

Like notifications, `done` and `error` are reported once Rho waits for you, so queued messages do not report between turns. Rho clears its status on exit. Messages are the wait reason, the sign-in hint, or the first line of an error; prompts and assistant replies are never sent. Rho reports only after the terminal answers the protocol's support query at startup, and tmux and screen do not forward it. Set `RHO_PROGRAM_STATUS=1` to report without asking, for example when SSH latency delays the reply, or `RHO_PROGRAM_STATUS=0` to turn reports off.

`/login`, `/logout`, `/refresh-models`, and `/model` handle credentials, model lists, and the conversation model. Use `/agents` to inspect reserved internal agents and set their model overrides.

## Project and global instructions

Rho loads instructions from `AGENTS.md` only. With the default system prompt, discovery runs in this order:

1. Global instructions at `~/.rho/AGENTS.md`.
2. Project `AGENTS.md` files from the git root through the current working directory, including each directory on that path. Outside a git repository, only the current directory's `AGENTS.md` is discovered.

More specific files appear later and take precedence when instructions conflict. Rho does not load `CLAUDE.md`, `.cursor/rules`, or `.github/copilot-instructions.md` as instructions.

Run `/init` in the [interactive TUI](/interactive-tui#commands) to survey the repository and create a concise `AGENTS.md` at its git root (or in the current directory outside a repository). The survey focuses on build/test/lint commands, layout, non-obvious conventions, and contribution rules. Existing instructions keep their structure and voice; `/init` makes targeted edits rather than replacing them. Other tools' instruction files may inform the survey, but the output is always `AGENTS.md`.

`/init` starts a model turn using a built-in skill and the active agent's file tools. It is unavailable during a running turn, in Plan permission mode, or when the active agent lacks the required skill, write, or file-edit tools. Normal write permissions still apply.

Instructions are cached for the current session and re-read from disk whenever you start or switch to a different session: `/new` (or `/clear`), `/resume` of another session, or cross-session tree selection. After `/init` or a manual instruction edit, start or switch sessions to load the updated global and project files, or restart Rho. Model switches and same-session tree navigation do not reload `AGENTS.md`. [Added workspace directories](/tools-workspace#additional-workspace-directories) load their own `AGENTS.md` files too. `--no-system-prompt` omits instruction files entirely.

If an `AGENTS.md` file exists but Rho cannot read it, for example because of its permissions or because it is not UTF-8 text, the session runs without it and shows a notice with the path and the reason. A missing file is normal and shows nothing. A session on another runtime, such as Claude Code, repeats the notice each turn that runs without the file; Rho does not check the files that runtime reads itself.

Use `/remember <text>` in the [interactive TUI](/interactive-tui#commands) to append one bullet to the Git-root `AGENTS.md` (or the current directory's file outside a repository). Use `/remember global <text>` for an instruction that applies across projects:

```text
/remember run the tests before committing
/remember global keep explanations concise
```

The text must be a non-empty single line. Rho creates the file if needed, preserves existing instructions, and adds the new instruction to the current conversation without starting a model turn. The file is re-read whenever you start or switch to a different session, as described above. `/remember` is available only between model turns. In a session's folder of [worktrees of several repositories](/daemon#sessions-in-worktrees), where the original folder's `AGENTS.md` applies, `/remember <text>` refuses: add the instruction to that file instead. To revise or remove instructions, edit `AGENTS.md` directly. Global instructions always live at `~/.rho/AGENTS.md`, even when `RHO_HOME` redirects Rho's data directory.

## CLI overrides

`--provider`, `--model`, `--auth`, and `--reasoning` override the loaded config for the current invocation. Add `--save` to write them as the future default.

```bash
rho --provider openai --auth api-key --model gpt-5.6-sol
rho --reasoning high
rho --provider openai --auth api-key --model gpt-5.6-sol --save
```

Without `--auth`, a provider selected by `--provider` or a `provider/model` reference uses an auth mode that has a stored credential or `RHO_<NAME>_API_KEY` set, the same way the `/model` picker does: [an account you signed in to before an API key](/authentication-and-models#providers). It falls back to the provider's default auth only when none does. For example, `rho --model my-proxy/some-model run "hi"` sends the key saved with `/login my-proxy`.

`--config` selects the file to load and save. It does not override those keys:

```bash
rho --config ~/.rho/config.toml run "..."
```

The interactive TUI refuses `--config`, since its session runs in the [daemon](/daemon#daemon-backed-tui) and uses the config in the daemon's Rho home. To use another config there, set `RHO_HOME`.

The exact `--provider`, `--auth`, and `--model` combination for each provider is on its [provider page](/authentication-and-models#providers).

`--no-system-prompt`, `--no-tools`, `--no-subagents`, and `--agent` apply only to the current run and are not saved. `--no-system-prompt` and `--no-tools` must come before a subcommand (`rho --no-tools run "..."`). `--no-subagents` and `--agent` may appear before or after the subcommand. `--no-subagents` matches `behavior.enable_subagents = false`.

## Reasoning options

`model.reasoning` is the thinking level: `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, and `max`.

Rho reads each model's advertised effort values from cached [models.dev](https://models.dev/) metadata and skips the rest in the TUI. `off` stays available for every model. Rho omits reasoning by default, or sends `effort: "none"` when the model advertises that value. Override the list with `supported_reasoning_levels` in `~/.rho/models.toml`. See [Local model metadata](#local-model-metadata).

For supported OpenAI Responses providers, `off` omits the reasoning object. Other levels send `reasoning.summary = "auto"` with the matching effort.

Local Ollama and [config-defined OpenAI-compatible hosts](/providers/openai-compatible) send `reasoning_effort`, including `"none"`, when capability metadata is missing or the model supports reasoning. A custom host's borrowed `catalog` keeps Off only for models that advertise `"none"`. Rho omits the field when metadata says reasoning is not configurable, because those APIs treat a missing field as thinking on. Switching models maps an unavailable level to the closest lower supported level. When metadata is missing or uses an unsupported scheme, Rho keeps the full list rather than guessing.

Whether reasoning text is shown, zen mode, and output streaming are display settings. See [Transcript display](/interactive-tui/transcript#display-modes) and [Text streaming](/interactive-tui#text-streaming).

## Advisor mode

Advisor mode gives the agent an `advisor` tool backed by a second model. That model reviews the session transcript and has no tools of its own.

Details: [Advisor mode](/configuration/advisor-mode).

## Prompt templates

A Markdown or text file becomes a slash command. The filename is the command. The file contents are the prompt.

- `~/.rho/prompts/review.md` makes `/prompt:review` available everywhere. This folder is always in your home, even when `RHO_HOME` redirects Rho's data directory.
- `.rho/prompts/review.md` makes `/prompt:review` available in that project and its subdirectories.
- A project file overrides a global file with the same name.

```text
Review this code for correctness, security, and maintainability.
```

Inline config overrides a file with the same name:

```toml
[prompt_templates]
review = "Review this code for correctness, security, and maintainability."
```

`/prompt:review src/config.rs` expands to the template text plus `src/config.rs`. Tab in the command palette expands without sending. Enter expands and sends. Names may contain letters, numbers, `-`, and `_`, and cannot duplicate built-in command names.

Placeholders put arguments inside the template instead of after it:

- `$ARGUMENTS` is all text after the command.
- `$1`, `$2`, … are the whitespace-separated arguments. Double quotes group words with spaces: `/prompt:fix "login bug" src/auth.rs` makes `$1` = `login bug`. Single quotes stay literal, so apostrophes are safe.
- A missing argument expands to nothing.

```text
Compare $1 with $2. Focus on: $ARGUMENTS
```

A template with any placeholder no longer gets the text appended. Its palette entry lists the arguments it takes, such as `/prompt:compare [$1] [$2] [arguments]`, and Tab completes the command so you can type them first. Template files reload while Rho runs. The session lists its commands in the daemon, so the TUI asks it to read its command files again each time you start typing `/`, and a `/prompt:<name>` the session does not list yet waits for that read before it sends. A file written since then runs without a restart, during a turn too; a name no file holds is refused once the read answers. Skills, workflows, and agent definitions added while Rho runs are listed the same way. Inline `[prompt_templates]` changes apply to new and reopened sessions, without a restart.

## Model aliases

`[model.aliases]` maps a short name to a concrete model so a pinned id lives in one place. A value is `provider/model` or a bare model id, which keeps whichever provider is otherwise selected. Model ids may contain `/`.

```toml
[model.aliases]
deep = "anthropic/claude-opus-4-8"
fast = "gpt-5.6-luna"
openrouter-deep = "openrouter/anthropic/claude-sonnet-4"
```

Reference an alias with `@`. The prefix distinguishes aliases from concrete ids, so a missing alias is a configuration error.

```toml
[model]
model = "@deep"

[internal_agents.session-title]
model = "@fast"
```

The same syntax works with `rho --model @deep`, `/model @deep`, and `model: @deep` in [agent definition frontmatter](/subagents). Rho resolves aliases before any model-specific behavior and never rewrites the mapping. A concrete model id is always literal, even when an alias has the same name. Saving config keeps the `@deep` reference rather than its expansion while the selected concrete model still matches. Alias values must be concrete models, so they cannot begin with `@`. Every provider-qualified alias is validated at load, including aliases that are not selected.

## Local model metadata

`~/.rho/models.toml` overrides catalog fields for one model. `RHO_HOME` moves this file with the rest of `~/.rho`. `RHO_MODELS_PATH` selects a different file. The same `[models]` tables also work in `~/.rho/config.toml`; for a model both files name, `models.toml` wins.

Without this file, Rho uses the catalog window. For GPT-5.5 and GPT-5.6 that is the [models.dev](https://models.dev/) input limit. Codex GPT-5.5 keeps a 400k effective window because that is the product limit. Set `usable_context_window` to raise or cap the budget Rho shows and uses for [auto compaction](/configuration/compaction):

```toml
[models."openai-codex/gpt-5.6-sol"]
usable_context_window = 272000
```

The key is `provider/model`. You can also set `effective_context_window` and `supported_reasoning_levels`. Set `catalog` to a models.dev provider slug, or to `provider/model`, to borrow that catalog row for a custom host. Local values win over catalog data. Restart Rho or switch models after you edit the file.

```toml
[models."cliproxyapi/claude-sonnet-4-5"]
catalog = "anthropic"

[models."cliproxyapi/opus-thinking"]
catalog = "anthropic/claude-opus-4-6"
```

The catalog window can sit above a model's long-context price tier. Rho does not clamp it.

With `[providers.cliproxyapi]`, Rho looks up discovered IDs automatically. You don't need `models.toml` unless you want to override the result. An explicit `catalog` takes precedence, even if that source is missing. Otherwise Rho checks the full ID first, so `openai/gpt-5.5` uses that exact models.dev entry.

If there's no exact match, Rho recognizes one account prefix. For example, `work/gpt-5.5` and `work/openai/gpt-5.5` can use the same metadata as `gpt-5.5`. The bare model ID must match exactly one canonical lab, and any lab after the prefix must match it. Rho uses that lab’s prices, not a reseller’s. If only the canonical entry exists, prices stay unknown. Ambiguous and unknown IDs still work. Rho always sends the original ID, including any prefix, to the proxy.

A custom host with `catalog_mode = "model-id"` looks up the unsplit `slug/model` id among models.dev serving providers first. When no provider publishes that id, as with `alibaba/qwen3.8-flash-next`, which only resellers serve, Rho falls back to the canonical [models.dev model page](https://models.dev/models/alibaba/qwen3.8-flash-next/) for the same id. That entry fills the context window, output limit, image input, and whether the model reasons. It has no prices or effort values, so cost stays unknown and, for reasoning models, the picker keeps every level. Set `catalog` or the fields above in `models.toml` to fill the rest.

Image input comes from models.dev `modalities.input`. When the catalog lists a model as text-only, Rho replaces images from `read_file`, MCP tools, and attachments with a short text note before sending the request. Models with no catalog row still receive images. Set `image_input` to override the catalog:

```toml
[models."cliproxyapi/my-text-model"]
image_input = false
```

## Internal agent models

Rho uses reserved internal agents for session titles, the [`advisor`](/configuration/advisor-mode) tool, Auto permission classification, [compaction summaries](/configuration/compaction#summarizer-model), and [suggested next messages](#suggested-next-message). Most roles follow the active conversation provider, model, and auth. Run `/agents`, select the role, and press Enter to choose a model. **Use conversation model** removes that role's override. Changes apply to the next invocation and save at once.

`advisor` and `permission-classifier` have no default and no conversation-model fallback. Advisor mode stays inactive until a model is chosen. Interactive startup opens the classifier picker for Auto when no model is set; cancelling it falls back to Supervised. The classifier defaults to low reasoning when a model is first selected.

The advisor picker also lists `claude-code/…` rows when `claude-agent-acp` is installed. Choosing one runs the advisor on [Claude Code](/configuration/advisor-mode#claude-code-as-the-advisor). When the advisor model supports configurable reasoning, Rho carries the previous level, or the advisor default, onto the new model.

`/config` → **Agent** exposes advisor model, advisor reasoning, permission classifier model, and permission classifier reasoning.

```toml
[internal_agents.session-title]
provider = "openai"
model = "gpt-5.6-luna"
auth = "api-key"
```

Without `auth`, an entry on the conversation's provider uses the auth chosen for the conversation. Otherwise it uses the sign-in [a new conversation on that provider would](/authentication-and-models#providers), and Rho does not write that pick to the file. Model aliases work here.

The `session-title` agent names a session from its first message, images included, as that prompt starts, and names each delegated run from its task. It is given the read-only file tools (`read_file`, `grep`, `glob`, `list_dir`) so that a message such as `implement docs/plan.md` is named after the plan rather than the file name; a message that says what the work is gets its title in one request. The title model therefore sees the first message's images and may see workspace files, and each title costs a small agent request rather than a bare completion, so pick a fast, cheap model that accepts images. Its reads follow the workspace's read policy and your [`before_tool_use` hooks](/hooks#events), with nobody to approve a read the policy would ask about, which is denied. If the title request fails or returns no usable title, Rho logs `could not title session` with the session ID. The session keeps its first message as its name, and the next prompt tries again using that first message.

`prompt-suggestion` is a reserved agent name too: an agent file of your own with that name no longer loads. See [Suggested next message](#suggested-next-message) for what its model reads.

The same table sets the model of a read-only [plugin agent](/integrations/plugins#plugin-agent-models); `/agents` writes it when you pick one. An entry applies by ID to any Rho agent Rho does not reserve, so it also reaches an agent file of your own with that ID.

## Suggested next message

After a reply, Rho can ask a model what you are likely to type next, and show it in gray in the empty message box, where [`Tab`](/interactive-tui#keyboard-shortcuts) takes it. Nothing is ever sent for you. It is off by default. Turning it on adds one small extra request after each of your turns, on the session's model unless you choose another. Turn it on with `/config` → **Agent** → **Suggest next message**, or:

```toml
[behavior]
suggest_next_message = true
```

A change applies at once, and turning it off takes back a suggestion that shows. Rho 3.33.0 and earlier refuse a `config.toml` with this key: remove the line after a downgrade.

The request uses low reasoning and no tools. It holds your last three messages and the end of the agent's last reply, at most about 4,000 tokens. It never holds tool output, the output of a `!` command, or the rest of the conversation. A file an editor attaches to your message as text counts as part of the message. Messages other sessions and Rho itself wrote are left out, but a saved message that an agent outside Rho sent through [`rho mcp serve`](/mcp-server) reads as yours. The [usage ledger](/usage-ledger) records the request as `suggestion`, and it counts in the session's cost.

To use another model, choose one for the `prompt-suggestion` agent in `/agents`, or in config:

```toml
[internal_agents.prompt-suggestion]
provider = "openai"
model = "gpt-5.6-sol"
auth = "api-key"
```

**While suggestions are on, the provider of the model you choose sees the end of every conversation**, whatever model the conversation itself runs on. Claude Code, Antigravity, Devin, and Kiro sessions have no Rho model of their own, so they get suggestions only once you choose one. They use your messages since the daemon loaded the session.

You get one only after a turn you started has finished, with nothing running, queued, or waiting for an answer. A guest's message to a shared session counts as yours. Sessions that aren't saved, `/side` included, get none. Turns another session, a trigger, or finished background work started bring none. A new turn, a compaction, or a rewind takes the suggestion back. It is never saved. Rho shows none when the model finds no clear next message, when the request fails, or when the answer has more than one line, over 200 characters, invisible characters, a link, or a `/`, `!`, `$`, or `@` at the start.

## Edit tool

`edit_tool` under `[behavior]` selects the file edit tool exposed to the model. It defaults to `auto`. Only one edit tool is registered at a time.

| Value | Exposed tool | Format |
| --- | --- | --- |
| `auto` | preferred for the active provider | Built-in catalog. Switches when the provider changes |
| `apply_patch` | `apply_patch` | Codex-style, multi-file patch documents |
| `str_replace` | `str_replace` | Exact `old_string` to `new_string` replacement in one file |

```toml
[behavior]
edit_tool = "auto"
```

`auto` is a preference, not a tool name. Rho keeps `auto` in config and advertises the concrete format the active provider's models were trained on. Custom providers can override that choice:

```toml
[providers.custom.vllm]
base_url = "http://127.0.0.1:8000/v1"
edit_tool = "apply_patch"
```

Built-in providers have no per-provider override. They use this table unless you pin a global `behavior.edit_tool`.

| Provider | Preferred format | Why |
| --- | --- | --- |
| `openai-codex` | `apply_patch` | Codex trains on Codex-style patches |
| `anthropic` | `str_replace` | Claude Code trains on exact string replace |
| `xai` | `str_replace` | First-party agent tooling uses string replace |
| all others | `str_replace` | Rho default when no first-party match is known |

Pinned values stay fixed across provider changes. A change from `/config` applies to new sessions. Auto also switches live when you change providers mid-session. Rho 3 removed the `hashline` format, and the [2.x upgrade](#upgrading-from-rho-2-x) rewrites it to `str_replace`. Format details: [Edit formats](/tools-workspace/edit-format).

## Behavior

These keys live under `[behavior]`.

`enable_subagents` controls the `agent` and `agents` tools. It defaults to `true`. Set it to `false` to remove both tools and tell the model not to delegate. The change applies to the next session. `--no-subagents` does the same for one run.

`agent_concurrency` is the maximum number of delegated agents that may run at once, including background runs. It defaults to `10` and takes `1` to `512`, or `"unlimited"` for no cap. A change applies immediately, to and from `"unlimited"` too. Running agents keep their slots, and queued agents start in order as slots free up. A Rho subagent waiting for an answer to its question gives its slot back, and takes one again, ahead of agents yet to start, before its next model request; it shows `queued` meanwhile. The daemon shares this budget across all its sessions ([Subagents](/daemon#subagents)). `RHO_AGENT_CONCURRENCY` is no longer read. `RHO_CLAUDE_AGENT_CONCURRENCY` sets a lower cap for claude-cli runs within it, always `min(total, claude_cap)`; it is unset by default, and `"unlimited"` leaves it on. Each agent holds about 3 open files: the daemon and `rho run` raise their own limit on them, up to the system's hard limit, and log a warning when that one is low (`rho run` only with `RHO_LOG` set). The commands agents run inherit it.

Rho 3.28.0 and earlier refuse `"unlimited"` and numbers over `64`: after a downgrade, no new session opens until you change the line.

`max_session_depth` is the deepest a session started through the [`sessions` tool](/sessions#starting-and-driving-other-sessions) or [`rho mcp serve`](/mcp-server#limits) may run: a session a person opens is depth 0, a session it starts is depth 1, and each session in between adds one, across machines too. It defaults to `10` and must be at least `1`. A change applies to sessions opened afterwards, to the [triggers](/tools-workspace/triggers#what-an-agent-may-do) an agent adds at once, and to `rho mcp serve` when it starts; its `--max-depth` flag overrides it, and a config that does not load leaves it the default, with a warning. A session keeps the depth it opened at however deep the session that prompts it runs. Past the limit, a start is refused with `session depth budget: limit 10, asked 11`, naming this key. It is a tripwire against runaway recursion, not a sandbox.

`max_peer_conversation_hops` is how often two sessions that did not start each other may prompt each other in reply, since the count last started over: a `prompt` sent from a turn that the prompted session started or joined, or that took its notice, counts one hop, whether it starts a turn or joins one ([peer conversations](/daemon#sessions-other-sessions-start)). It defaults to `20` and must be at least `1`. A change applies to sessions opened afterwards. The count starts over once a person writes to either session, or the session that started one of them writes to that one. A session and one it started never count. Past the limit, the prompt is refused with `peer conversation budget: limit 20, asked 21`, naming both sessions, what starts the count over, and this key. It is a tripwire against two sessions replying to each other forever.

`provider_max_retries` is how many times one turn asks the model provider again after its first request fails in a way that may pass, such as a refused connection, a rate limit, or a server error. It defaults to `9`; `0` means no retries. The wait before each retry doubles from 1 second and is never longer than 5 minutes, so 9 retries wait about 8.5 minutes in all. When the provider asks for a longer wait (`Retry-After`), Rho takes it, up to the same 5 minutes, so a provider that keeps asking for that long holds a turn for up to 45 minutes. A sign-in failure or another permanent error still ends the turn at once, and a malformed response is retried only once. While a turn waits more than 4 seconds, a notice says which retry comes next and when. Cancel the turn to stop waiting. A change applies to sessions opened afterwards, and to the subagents they start. Session titles use it too, within their 60-second limit. An automatic [compaction](/configuration/compaction) gets as many retries of its own. `/compact`, `/handoff`, the permission classifier, and the advisor ask once and never wait to retry.

`inline_shell` selects the shell for `!` and `!!` in the TUI. It defaults to `bash` on macOS and Linux and `powershell` on Windows. See [inline shell](/inline-shell).

`workspace_rewind` enables native file-tool checkpoints and `/rewind`. It defaults to `true`. Toggle `/config` → **Agent** → **Workspace rewind**, or opt out explicitly:

```toml
[behavior]
workspace_rewind = false
```

Restart Rho after changing it. Checkpoints from the old experimental version lack pre-turn conversation boundaries and cannot be rewound; they are rejected before any files change.

Checkpoints capture original file contents for `write` and the selected native edit tool. Shell (`bash`), process, Git, network, database, service, and other untracked tool effects are **not captured**; recorded untracked effects show a **limited** badge in `/rewind`. `/tree` changes conversation state only. `/rewind` restores captured files and returns the conversation to **before** the selected turn, preserving the old branch. Conflicting or unsupported paths stay unchanged; a partial restore does not select a different conversation state.

Checkpoint journals live at `<session>/workspace-checkpoints/checkpoints.jsonl`. The per-file capture budget is **2 MiB**: larger files are marked unsupported, and a transcript notice names the budget, limit, and file size. The serialized per-session journal budget is **64 MiB**: a turn that would exceed it is not appended, and a visible notice names the budget, limit, requested total, and turn size. Further capture pauses for that running session; earlier turns remain rewindable. See [workspace checkpoints](/sessions#workspace-checkpoints) for storage and privacy details.

`trust_project_hooks` lets sessions run the hooks in a project's `.rho/hooks.toml`, for every project on this machine. It is off until you set it, in `/hooks`, `/config`, or here, and until it is on, a project's hooks that block commands don't run either. A change applies to sessions opened afterwards, and `RHO_TRUST_PROJECT_HOOKS` overrides it for the sessions you open with it. See [Trust](/hooks/protocol#trust). Rho 3.32.0 and earlier refuse a `config.toml` with this key: remove the line after a downgrade.

`advisor_mode` controls whether the advisor tool is available. It defaults to `false`. See [Advisor mode](/configuration/advisor-mode).

## Git

These keys live under `[git]`.

`worktree_from_remote` decides where a [session worktree](/daemon#sessions-in-worktrees) starts. It defaults to `true`: Rho fetches the `origin` remote's default branch (`origin/main`, say) and starts the worktree's branch there, so a session starts from what the remote has even when your checkout is behind. Without an `origin`, or when the fetch fails or takes over 30 seconds, the worktree starts from `HEAD`. Set it to `false` to always start from your checkout's `HEAD`, as before:

```toml
[git]
worktree_from_remote = false
```

Toggle it in `/config` → **Git**. The change applies to the next worktree.

## Runtime defaults

Set a default model and selectable options for new sessions on external runtimes (`claude-cli`, `antigravity`, `devin`, `kiro`) under `[runtime_defaults.<runtime>]`:

```toml
[runtime_defaults.claude-cli]
model = { provider = "claude-code", model = "opus" }

[runtime_defaults.devin.options]
platform = "macos"
```

- **New sessions only.** Running sessions keep their current model and options.
- **Precedence per field.** An explicit choice (or child-session setting) overrides an agent definition, which overrides a saved runtime default, which overrides the program's own default.
- **Inherit or reset.** Leave out `model` or an option to use the program's own default; remove the `[runtime_defaults.<runtime>]` table to reset everything for that runtime.
- **Unavailable values.** If a saved model or option is no longer offered when a new session opens, Rho falls back to the program's default for that field and shows a notice without changing `config.toml`. If no list has been seen yet, the saved value is passed through as configured. If a runtime only advertises an option after a model is selected (such as Kiro's `effortLevel`), a saved value for it is passed through instead of discarded.
- **Per machine.** Runtime defaults stay on this machine and are not copied by settings sync.

## Source control forges

The [daemon](/daemon#pull-requests) uses `gh` on github.com and `glab` on gitlab.com without a `[forges]` entry. Install the CLI on the daemon machine and sign in there.

For GitCafe, Gitea and Forgejo on Codeberg, install the CLI on the daemon machine and sign in once as the user running rho. No `[forges]` entry or token export is needed. Explicit entries take precedence.

| Host | CLI | Sign in |
| --- | --- | --- |
| git.cafe | `cafe` | `cafe auth login` |
| gitea.com | `tea` with `tea api` | `tea login add` and select `https://gitea.com` |
| codeberg.org | `tea` with `tea api` | `tea login add` and select `https://codeberg.org` |

On Windows, rho looks for `cafe.exe` on the daemon’s `PATH`. Check that `cafe --version` prints a version. The standalone Windows 0.14.1 executable returned no output in testing, so GitCafe support on Windows is unverified.

Rho uses the saved `tea` login whose URL matches the host, not the default login. Use `tea login list` to check that there is one matching login. For another Gitea or Forgejo server, copy Rho's script and change the host (see [Git host scripts](/integrations/forge-adapters#git-host-scripts)), or use a [forge adapter](/integrations/forge-adapters).

These three providers read PR state, description, branches and change counts. They don't fetch checks, comments or diffs, or make changes. For a fork, link the pull request by URL (`/pull/42` on GitCafe and `/pulls/42` on Gitea and Codeberg). Branch discovery on Gitea and Codeberg checks up to 100 open and then 100 closed PRs. If the search is incomplete, link the PR by URL.

For GitLab.com, run `glab auth login --hostname gitlab.com`. Link a merge request by URL, or use `!42` or `group/subgroup/project!42` in a GitLab checkout. Rho shows jobs from the current head pipeline, comments, review threads and the diff. It can post comments and mark a merge request as draft or ready. To prevent GitLab quick actions, quote lines starting with `/` in comments.

Rho offers a plain merge commit only when it can confirm that the project and merge request allow it without squashing, auto-merge or source branch deletion. It checks the settings again before merging and sends GitLab the reviewed head SHA. Use GitLab directly for other merge methods. An explicit gitlab.com entry overrides the built-in integration. For self-managed GitLab, use an adapter.

`[forges]` adds another host. Each entry is named by its host and has either `gh`, for a GitHub Enterprise server, or `command`, for any other forge.

`gh` says which `gh` to run:

```toml
[forges."ghe.example.com"]
gh = "gh"
```

`gh` is one of:

- A name, such as `"gh"` or `"gh-work"`: the program your terminal would run, [found as `gh` is for github.com](/daemon#pull-requests).
- An absolute path, or one from your home, such as `"~/bin/gh"`.

Sign that `gh` in to the host on the daemon's machine with `gh auth login --hostname ghe.example.com`.

A github.com entry replaces the `gh` rho finds by itself:

```toml
[forges."github.com"]
gh = "/opt/gh/bin/gh"
```

`command` runs a [forge adapter](/integrations/forge-adapters), a program that connects a forge such as Gitea or GitLab:

```toml
[forges."git.example.com"]
command = ["rho-forge-gitea", "--url", "https://git.example.com"]
env_from_env = { GITEA_TOKEN = "GITEA_TOKEN" }
```

- `command` is the program and its arguments. The program is a name on your login `PATH`, an absolute path, or one from your home. rho runs it without a shell, from your home folder. github.com takes no `command`.
- `env_from_env` is optional. It names the variables the adapter gets from your login environment, as for an [MCP server](/integrations/mcp#stdio-servers): each key is the name the adapter sees, and its value the name in your environment. The adapter gets no other variables but the base ones, such as `PATH` and `HOME`. Put a token in your environment, never in `command`.

A host without an entry works in part while `gh` holds a sign-in for it: clients can act on its pull requests, and a session can link one from a workspace whose `origin` is there. A token in `GH_ENTERPRISE_TOKEN` names no host, so it does not count as a sign-in: add an entry for the host you use it with. The daemon looks up the pull request of a session's branch only on built-in hosts and hosts with an entry.

Write the host in lowercase, with no scheme, port or path. A change applies without a restart. Only your own `~/.rho/config.toml` can hold these entries, never a repository's files, since each names a program the daemon runs. A rho older than this section refuses a config that has it, and one older than `command` refuses an entry with that, so remove them before going back to one.

## Codemode

The `codemode` tool composes native and MCP sibling tools in a Starlark script. It is available whenever tools are enabled. `[codemode] mode` matches Pi's `codemode.mode` and controls how the other tools are presented:

```toml
[codemode]
mode = "on" # or "only"
```

- `on` (default): native sibling tools such as `read_file`, `write`, and `bash` stay declared next to `codemode`; the model may use either.
- `only`: only `codemode` and `tool_search` are declared. Native siblings remain executable through script `call_tool`.

`/codemode on|only` changes the next model request without rebuilding the runtime and saves the preference. Neither mode is a permission level: nested calls inherit `permission_mode`. MCP tools, OpenAPI tools and [rarely used built-ins](/tools-workspace/codemode#modes) are script-only in both modes. Top-level `tool_search` returns its matches' full argument schemas for the model to call through `codemode`; it never changes the declared tools. See [Codemode](/tools-workspace/codemode).

Scripts call one tool with `call_tool(name, args)` or run independent calls concurrently with `call_tools([(name, args), ...])`, which returns results in order. Pass argument dictionaries and the tool names `list_tools()` returns, even if a proxy declares a tool to the model under a longer name. Results are native Starlark dictionaries with `"is_error"`, `"content"`, and `"data"` keys; use bracket indexing, not dot access. A batch runs up to 4 calls at once, the same width as a model-issued parallel tool batch, and the whole batch counts toward the 64-call limit per script before any call starts. Script `list_tools()` and `search_tools(query)` return `{name, description}` rows; `describe_tool(name)` adds the parameter and `data` schemas. A script that fails keeps its printed output and call log. See [Codemode](/tools-workspace/codemode) for the full guide.

## Browser

`[browser]` sets up the headless browser the daemon runs for the [browser tools](/tools-workspace/browser). By default it is the [chrome-headless-shell](https://developer.chrome.com/blog/chrome-headless-shell) build each rho release pins. It is downloaded into `~/.rho/browser/` on the first browser call and checked against its pinned size and SHA-256. `rho browser install` downloads it ahead of time and starts it once to check that it runs here. A build without the default `browser` Cargo feature still reads the table but has no browser.

```toml
[browser]
# executable = "/usr/bin/google-chrome" # run this browser instead of downloading one
# sandbox = false # run pages without Chrome's sandbox; read below first
unload_idle_after = "5m"
# javascript_exec = true # offer the javascript_exec tool
# upload_dir = "/home/me/rho-uploads" # offer file_upload, with files from here
```

- `executable`: the absolute path of a Chromium-based browser to run instead, such as a system Chrome. rho starts it with `--headless`, and downloads nothing.
- `sandbox`: Chrome's sandbox stays on unless this is `false`. rho never turns it off on its own, and logs a warning each time it starts the browser without it.
- `unload_idle_after`: how long the browser may go unused before it closes, as a duration such as `90s` or `10m`. A client watching a tab keeps it in use, and so do a person who has taken the browser over and a [download](/tools-workspace/browser#downloads) that is still running. It defaults to `5m`, which covers about 72% of the gaps between web tool calls in saved rho sessions. Starting the browser again takes about a tenth of a second, but its tabs are gone.
- `javascript_exec`: `true` offers the `javascript_exec` tool, which runs the model's JavaScript in the page with the page's own privileges. Off by default. Read [opt-in tools](/tools-workspace/browser#opt-in-tools) first.
- `upload_dir`: an absolute directory whose files `file_upload` may set on a page's file input. Setting it offers the tool. Files outside it, after following links, are refused; rho never uploads from the workspace.

Each launch gets a fresh, empty profile in a directory only you can read, deleted when the browser closes. Each session gets its own browser context, so sessions share no cookies or storage with each other or with your own browser. A change to `[browser]` takes effect on the next browser call, without restarting the daemon. A change to `executable`, `sandbox` or `unload_idle_after` closes the running browser; `javascript_exec` and `upload_dir` change only which tools sessions get.

### When the browser cannot start

The error names the cause rho found and how to fix it:

- **Missing libraries.** On a minimal Linux install the browser may lack shared libraries such as `libnss3.so`. Install them; on Debian and Ubuntu, `deb.deps` beside the executable lists the packages.
- **Restricted user namespaces.** Ubuntu 24.04 and later set `kernel.apparmor_restrict_unprivileged_userns = 1`, so Chrome's sandbox cannot start and the browser exits with `SIGTRAP`. Let the browser create user namespaces with an AppArmor profile. Save this as `/etc/apparmor.d/rho-chrome-headless-shell`, with the path from the error in place of the one shown. The `*` stands for the pinned version, so the profile keeps working after rho moves the pin:

  ```text
  abi <abi/4.0>,
  include <tunables/global>

  profile rho-chrome-headless-shell /home/you/.rho/browser/chrome-headless-shell/*/linux64/chrome-headless-shell-linux64/chrome-headless-shell flags=(unconfined) {
    userns,
    include if exists <local/rho-chrome-headless-shell>
  }
  ```

  Then load it with `sudo apparmor_parser -r /etc/apparmor.d/rho-chrome-headless-shell`. The profile lets whatever binary sits at that path create user namespaces, so keep the path in a directory only you can write, as `~/.rho` is by default. The other fix is `sandbox = false`, which runs every page without Chrome's sandbox.

## Tool output limit

`output.max_output_bytes` is how much output Rho keeps from [tool](/tools-workspace) calls such as command output, file reads, and loaded skills. It defaults to `64000` and must be at least `1`. A longer command output keeps its start, more of its end, and its exit code, with a line where the middle was that says how many bytes are left out. A limit of only a few hundred bytes can cut these too. What a [`codemode`](/tools-workspace/codemode) script returns to the model stays within 64,000 bytes, even with a higher limit, and says when it was cut. The model calls `get_search_content` from scripts, so to read more of a stored page than that, its script returns a later slice of the text, such as `content[60000:]`.

`max_tool_output_lines` in `~/.rho/clients/tui.toml` is how many wrapped screen rows of a tool card show inline before the TUI collapses the rest. A shell card keeps the start and more of the end of its output, where errors are; other cards keep the start. It defaults to `10` and must be at least `1`. Delegated agent prompts use the same limit: they stream from the beginning, then keep a stable collapsed preview. Click the card or press `Ctrl+O` to expand the full prompt while it streams or after launch. Once the agent starts or finishes, run receipts and results appear before the prompt so they remain visible when collapsed.

`prompt_history_limit` in `~/.rho/clients/tui.toml` is how many sent composer prompts Rho keeps in `~/.rho/prompt-history.sqlite3` for up-arrow recall across sessions. `$RHO_HOME` moves that file. It defaults to `1000`, at most `10000`, and `0` disables persistence. Edit it in `/config` → **Display** → **Prompt history limit**. Lowering it deletes the oldest extras. **Clear prompt history** on the root page of `/config` clears the history after asking. This is separate from `/new` and `/clear`, which reset the conversation, not composer recall.

The TUI keeps unsent composer text and attachments, and what you entered on a surface and have not sent, in `~/.rho/tui-drafts.sqlite3`, readable by you alone. See [Leave a session](/sessions#leave-a-session).

## Update checks

`check_for_updates` in `~/.rho/clients/tui.toml` controls whether Rho checks the latest GitHub release at TUI startup. It defaults to `true`. A newer version shows an update notice in the session header and points to `rho update`.

`behavior.releases` in `config.toml` says which releases this machine updates to: `"beta"` for the 4.0 beta, and Stable without it. Change it with `rho update --beta` or `rho update --stable`, which also install the release ([Stable and the 4.0 beta](/automation-cli#stable-and-the-4-0-beta)).

## Questionnaire timeout

When the model could carry on without you, it gives each required question its own answer (`if_unanswered`) and says what it is going with. Such a form expires after 5 minutes by default, and the turn continues with those answers. The time counts from when the form reaches the front: a form queued behind another question or an approval gets its whole timeout once the ones before it close. A form the model truly needs you for has no fallback and waits. Set another duration in whole seconds, or `0` to make every form wait:

```toml
[questionnaire]
timeout_seconds = 0
```

Negative values, fractions, and strings are invalid. In `/config` → **Agent** → **Questionnaire timeout**, enter the seconds, or `0` for off. A change applies to new sessions. The 5-minute default was sized from measured times to answer a questionnaire while at the terminal; any key holds the form, so it only needs to cover noticing it.

The session enforces the timeout even with no client attached, using the value it opened with. Once you start filling in the form, it waits for your answer.

What the TUI shows, and what does not count as consent: [Questionnaire fallbacks](/interactive-tui#questionnaire-fallbacks).

## Push notifications

`push.grace_secs` is how long a request you must answer waits before the daemon sends its [push notification](/push#when-the-daemon-sends), so one you answer at your desk doesn't buzz your phone. It defaults to `10` seconds, from `0` to `3600`; `0` sends at once. It matters only once push is set up (`rho daemon push setup`).

```toml
[push]
grace_secs = 30
```

In `/config` → **Notifications** → **Push grace period**, enter the seconds. A change applies from the next request that starts a notification, without a restart. The 10-second default is not measured yet; it will be sized on a phone.
