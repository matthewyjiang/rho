---
title: Extension reference
---

<!-- Made by `cargo run -p rho-script --example extension_reference page`. Change `crates/rho-script/src/language.rs` or `crates/rho-script/reference/intro.md` instead. -->

This page lists every declaration and option available in an extension file. See [Experimental extensions](/integrations/extensions) for how command extensions work, and [Git host scripts](/integrations/forge-adapters#git-host-scripts) for `git_hosts`.

Rho's built-in providers use this format; loading custom user provider files is not supported yet.

Extension files are written in [Starlark](https://github.com/bazelbuild/starlark), a Python-like language. Every file starts with `extension()`. Rho reads that declaration without executing the file, so its arguments must be literal values (no expressions or calls to your own functions). Where a field takes a function, write its name, as in `read = read_limits` below.

Pass every argument by keyword; only the first argument of `level()`, `boolean()`, `number()`, `text()`, and `choice()` may be passed positionally (for example, `level(ReasoningLevel.OFF)`).

A command extension with a setting:

```python
extension(
    name = "Demo",
    version = "0.1.0",
    api = "experimental-1",
    description = "Show the branch in short Git status",
    settings = {
        "show_note": boolean("Explain changes to Git status", default = True),
    },
)

def before_command(cmd):
    if cmd.text == "git status --short":
        return change("git status --short --branch")

def after_command(cmd, result):
    if cmd.changed and cmd.settings.show_note:
        return note("Git status includes the branch")
```

A provider with an API key:

```python
extension(
    name = "Example",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use Example's models with an API key",
    providers = [provider(
        id = "example",
        format = Format.CHAT_COMPLETIONS,
        url = "https://api.example.com/v1",
        catalog = "example",
        logins = [api_key(env = "EXAMPLE_API_KEY", page = "https://example.com/keys")],
    )],
)
```

A provider that also shows a plan's usage in `/limits`:

```python
extension(
    name = "Example Plan",
    version = "0.1.0",
    api = "experimental-1",
    description = "Use your Example plan",
    providers = [provider(
        id = "example-plan",
        format = Format.ANTHROPIC,
        url = "https://api.example.com/plan/v1",
        catalog = "example",
        logins = [api_key(env = "EXAMPLE_PLAN_KEY")],
        thinking = [
            level(ReasoningLevel.OFF, request = {"thinking": {"type": "disabled"}}),
            level(ReasoningLevel.HIGH),
        ],
        limits = limits(url = "https://api.example.com/plan/usage", read = read_limits),
    )],
)

def read_limits(answer):
    return [
        bar(window = 5 * 60 * 60, left = answer["left"], resets = answer["resets_at"]),
    ]
```

<div class="reference">

## In `extension()`

### `extension()`

Declares the extension at the top of every file and what it adds to Rho.

| Field | Takes | What it is |
| --- | --- | --- |
| `name` | text | The name people see. |
| `version` | text | The extension's version, such as `0.1.0`. |
| `api` | text | The extension API version this file is written for: `experimental-1`. |
| `description` | text, optional | Short one-sentence summary of what the extension does. |
| `providers` | list of [`provider()`](#provider), optional | The model providers it adds. |
| `runs` | list of text, optional | Programs this extension's functions may start with `run()`, by name; they run with your permissions, without asking first. |
| `writes` | list of text, optional | Fallback folders `append_log()` may write to, such as `"~/.logs/projects"` or `"$LOG_HOME/projects"`; Rho uses the first whose base is set. |
| `settings` | names, each with [`boolean()`](#boolean), [`number()`](#number), [`text()`](#text) or [`choice()`](#choice), optional | Dictionary of user-configurable settings keyed by name, read in callbacks as `cmd.settings.show_note`. |
| `git_hosts` | fields as JSON, optional | Git hosts this extension connects to; see [Git host scripts](/integrations/forge-adapters#git-host-scripts). |
| `env` | list of text, optional | Environment variable names passed from your login environment to declared programs; requires `git_hosts`. |

### `provider()`

A model provider with one base URL, model list, and pricing source.

| Field | Takes | What it is |
| --- | --- | --- |
| `id` | text | Short identifier used in commands like `/model poolside/...`; saved sessions store it, so don't rename it later. |
| `format` | [`Format`](#format) | API request format the provider expects. |
| `url` | text | Base URL for API requests. |
| `catalog` | text | Provider name on models.dev used to look up prices, context limits, and reasoning levels. |
| `logins` | list of [`api_key()`](#api_key), [`browser_key()`](#browser_key) or [`account()`](#account) | Supported sign-in methods for this provider. |
| `name` | text, optional | Name people see; defaults to the extension's name. |
| `formats_by_model` | True or False, optional | Set to `True` when models use different API formats; Rho checks models.dev per model and falls back to `format`. Default: `False`. |
| `prices` | [`prices()`](#prices), optional | Pricing taken from another provider, for plans that don't list prices of their own. |
| `model_prefix` | text, optional | Prefix added to model names in API requests and stripped everywhere else. |
| `models_by_maker` | True or False, optional | Set to `True` when model IDs include a vendor prefix like `maker/model`, as on OpenRouter. Default: `False`. |
| `skip_free_models` | True or False, optional | Set to `True` to leave out models that models.dev lists as free. Default: `False`. |
| `default_model` | text, optional | Model ID selected by default. |
| `login_entry` | text, optional | Another provider's ID whose `/login` entry also includes these sign-in methods. |
| `thinking` | list of [`level()`](#level), optional | Supported reasoning levels and the extra request fields each sends; omit to use levels from models.dev. |
| `effort` | [`effort()`](#effort), optional | Where to place the reasoning level in requests when levels come from models.dev. |
| `listed_thinking` | [`listed_thinking()`](#listed_thinking), optional | Use when the provider's own model list reports each model's reasoning capabilities (as Anthropic's does) instead of models.dev. |
| `past_thinking` | [`PastThinking`](#pastthinking), optional | Where requests include reasoning from earlier assistant messages. Default: `PastThinking.REASONING_CONTENT`. |
| `tool_calls` | [`ToolCalls`](#toolcalls), optional | Whether the provider always sends complete tool-call fields or needs Rho to fill missing ones. Default: `ToolCalls.STRICT`. |
| `session_header` | text, optional | Request header that carries an ID for the conversation, for providers that use it for routing and caching. |
| `max_state_tokens` | whole number, optional | Maximum state size to send for `Format.SYSTEM_ONE`, measured in Rho's estimated tokens. |
| `limits` | [`limits()`](#limits), optional | Endpoint and parser for showing plan usage in `/limits`. |
| `gzip` | list of text, optional | URL paths under `url` that accept gzip-compressed request bodies. |
| `prompt_cache_seconds` | whole number, optional | How many seconds the provider keeps a cached prompt after its last use. |

### `prices()`

Borrows model pricing from another provider on models.dev.

| Field | Takes | What it is |
| --- | --- | --- |
| `catalog` | text | The provider's name on models.dev. |
| `prefix` | text, optional | Prefix that the pricing catalog puts in front of the same model names. |

### `api_key()`

Sign-in using an API key pasted by the user or read from an environment variable.

| Field | Takes | What it is |
| --- | --- | --- |
| `env` | text | Environment variable Rho can read the API key from instead. |
| `label` | text, optional | Label shown for the key; defaults to the extension's name plus "API key". |
| `method` | text, optional | Name of this sign-in method when a `/login` entry offers more than one; defaults to "API Key". |
| `shared_with` | text, optional | Another provider's ID that accepts the same key, letting Rho reuse a key saved there. |
| `page` | text, optional | URL where users can create or find an API key. |
| `hint` | text, optional | Short prompt shown before `page`; defaults to "Get a key at". |

### `browser_key()`

Browser sign-in flow that returns an API key to Rho.

| Field | Takes | What it is |
| --- | --- | --- |
| `env` | text | Environment variable Rho can read the API key from instead. |
| `authorize` | text | URL of the browser sign-in page. |
| `exchange` | text | URL Rho calls to exchange the browser callback for an API key. |

### `account()`

Account sign-in where the user enters a short device code on a web page.

| Field | Takes | What it is |
| --- | --- | --- |
| `id` | text | Identifier used by `/login` and saved credentials; don't change it later. |
| `env` | text | Environment variable Rho can read an access token from instead. |
| `client_id` | text | OAuth client ID issued by the provider. |
| `device` | text | URL that starts sign-in and issues the short code. |
| `token` | text | URL that issues and refreshes access tokens. |

### `level()`

One reasoning level and any extra request fields it sends.

| Field | Takes | What it is |
| --- | --- | --- |
| `level` | [`ReasoningLevel`](#reasoninglevel) | The reasoning level. |
| `request` | fields as JSON, optional | Extra JSON fields merged into the request body for this level. |

### `effort()`

How requests send the chosen reasoning level.

| Field | Takes | What it is |
| --- | --- | --- |
| `field` | [`EffortField`](#effortfield) | Which `EffortField` holds the reasoning level in the request. |
| `off_as_none` | True or False, optional | Set to `True` if all reasoning models accept `"none"` to turn reasoning off; otherwise `"none"` is sent only to models that list it. Default: `False`. |
| `send_unknown` | list of text, optional | Model IDs that receive the chosen reasoning level even when unlisted on models.dev; `"*"` matches all models. |

### `listed_thinking()`

Reads reasoning capabilities from the provider's model list and fills in whether reasoning can be turned off when the list omits it.

Each entry matches that exact model ID and longer IDs that continue with `-` (for example, `claude-opus-5` matches `claude-opus-5-20260724` but not `claude-opus-50`). When more than one entry matches, the longest prefix wins.

| Field | Takes | What it is |
| --- | --- | --- |
| `can_turn_off` | list of text, optional | Model ID prefixes whose reasoning can be turned off when the provider's model list doesn't say. |
| `always_on` | list of text, optional | Model ID prefixes whose reasoning is always on when the provider's model list doesn't say. |

### `limits()`

Endpoint and parser for reading remaining plan quota.

| Field | Takes | What it is |
| --- | --- | --- |
| `url` | text | HTTPS URL to fetch usage from; Rho attaches the user's credentials automatically. |
| `read` | function | Function that takes the parsed JSON response and returns a list of `bar()` entries (use `None` for a bar that couldn't be read). |

### `boolean()`

Boolean setting (`True` or `False`).

| Field | Takes | What it is |
| --- | --- | --- |
| `description` | text | Short description explaining what the setting does. |
| `default` | True or False | Default value used until the user overrides it; required. |

### `number()`

Whole number setting (signed 64-bit integer).

| Field | Takes | What it is |
| --- | --- | --- |
| `description` | text | Short description explaining what the setting does. |
| `default` | whole number | Default value used until the user overrides it; required. |

### `text()`

Text setting.

| Field | Takes | What it is |
| --- | --- | --- |
| `description` | text | Short description explaining what the setting does. |
| `default` | text | Default value used until the user overrides it; required. |

### `choice()`

String setting limited to a fixed list of values.

| Field | Takes | What it is |
| --- | --- | --- |
| `values` | list of text | Non-empty list of distinct string options to choose from, such as `["short", "full"]`. |
| `description` | text | Short description explaining what the setting does. |
| `default` | text | Default value used until the user overrides it; required. |

## In your functions

### `change()`

Returned by `before_command` to replace the command.

| Field | Takes | What it is |
| --- | --- | --- |
| `text` | text | Replacement command text to run. |

### `ask()`

Returned by `guard_command` to require human approval.

| Field | Takes | What it is |
| --- | --- | --- |
| `reason` | text | Explanation shown to the user alongside the command. |

### `stop()`

Returned by `guard_command` to block the command.

| Field | Takes | What it is |
| --- | --- | --- |
| `reason` | text | Explanation shown to both the model and the user. |

### `note()`

Returned by `after_command` to add a note for the model.

| Field | Takes | What it is |
| --- | --- | --- |
| `text` | text | Note text placed above the command result the model reads. |

### `bar()`

One usage bar shown in `/limits`.

| Field | Takes | What it is |
| --- | --- | --- |
| `window` | whole number or text | Limit window length in seconds, or a label such as `"Weekly"`. |
| `left` | number | Fraction of quota remaining, from `0` to `1`. |
| `resets` | text, optional | ISO 8601 timestamp when the limit resets, such as `"2027-01-02T03:04:05Z"`. |
| `note` | text, optional | Optional short note shown beside the bar. |

## Fixed choices

### `Format`

API wire format used for provider requests.

| Value | Meaning |
| --- | --- |
| `Format.CHAT_COMPLETIONS` | OpenAI Chat Completions API, supported by most providers. |
| `Format.ANTHROPIC` | Anthropic Messages API. |
| `Format.SYSTEM_ONE` | TypeSafe's System One API, for models that pick from given options instead of writing text, such as Jev. |

### `ToolCalls`

How strictly Rho validates tool calls returned by the provider.

| Value | Meaning |
| --- | --- |
| `ToolCalls.STRICT` | Expects every tool call to include both an ID and arguments. |
| `ToolCalls.LENIENT` | Allows missing tool-call IDs or arguments and fills in defaults. |

### `ReasoningLevel`

How much reasoning effort a model uses.

| Value | Meaning |
| --- | --- |
| `ReasoningLevel.OFF` | Reasoning turned off. |
| `ReasoningLevel.MINIMAL` | Minimal reasoning effort. |
| `ReasoningLevel.LOW` | Low reasoning effort. |
| `ReasoningLevel.MEDIUM` | Medium reasoning effort. |
| `ReasoningLevel.HIGH` | High reasoning effort. |
| `ReasoningLevel.XHIGH` | Extra-high reasoning effort. |
| `ReasoningLevel.MAX` | Maximum reasoning effort the model supports. |

### `EffortField`

JSON field used to send the reasoning level.

| Value | Meaning |
| --- | --- |
| `EffortField.REASONING_EFFORT` | Top-level `reasoning_effort` field, as in Chat Completions. |
| `EffortField.REASONING_OBJECT` | Nested `reasoning.effort` field, as on OpenRouter. |

### `PastThinking`

Where a request includes reasoning from earlier assistant messages.

| Value | Meaning |
| --- | --- |
| `PastThinking.REASONING_CONTENT` | In the message's `reasoning_content` field. |
| `PastThinking.CONTENT` | In a `thinking` part at the start of the message's `content`, as on Mistral. |

### `Shell`

Shell running the command, available as `cmd.shell`.

| Value | Meaning |
| --- | --- |
| `Shell.BASH` | Bash (Linux and macOS). |
| `Shell.POWERSHELL` | PowerShell (Windows). |

</div>
