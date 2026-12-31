---
title: Agent definition schema
---

Parent: [Agents and delegation](/subagents).

This is the parse contract for agent Markdown files. Unknown frontmatter keys and invalid values make the file invalid. Discovery skips an invalid user file and reports it (`/agents`, `rho` action `agents`), so other agents and startup are unaffected. Its agent stays unavailable until fixed: launching that id reports the file's error instead of falling back to a lower-precedence agent with the same id. Field order does not matter; `runtime` is resolved before `tools`.

```mermaid
flowchart TD
    file[name.md] --> fm[Frontmatter]
    file --> body[Markdown body]
    fm --> runtime{runtime}
    runtime -->|rho| rhoRules[Rho model and tool rules]
    runtime -->|claude-cli| claudeRules[Claude model and tool rules]
    runtime -->|antigravity| agyRules[Antigravity model and tool rules]
    runtime -->|devin| devinRules[Devin model rules, no tool list]
    runtime -->|kiro| kiroRules[Kiro model rules, no tool list]
    body --> prompt{prompt}
    prompt -->|extend| base[Base coding prompt plus body]
    prompt -->|replace| full[Body is full system prompt]
```

## File shape

```text
---
<yaml-like frontmatter keys>
---
<markdown body>
```

| Part | Rule |
| --- | --- |
| Frontmatter | Starts and ends with a line that is exactly `---` |
| Body | Markdown after the closing `---`. Trimmed. Used by `prompt` |
| Encoding | Text file, one agent |

## Frontmatter fields

| Field | Type | Required | Default | Allowed values / constraints |
| --- | --- | --- | --- | --- |
| `id` | string | no | file stem (`name` in `name.md`) | 1-64 chars; lowercase ASCII letters, digits, single hyphens only; no leading/trailing/double hyphen |
| `description` | string | yes | - | 1-1024 Unicode characters after trim; empty rejected |
| `runtime` | enum | no | `rho` | `rho` \| `claude-cli` \| `antigravity` \| `devin` ([a preview](/subagents/devin)) \| `kiro` ([a preview](/subagents/kiro)). `cursor` was removed in rho 3.10 and is a parse error that names `claude-cli` and `antigravity` |
| `prompt` | enum | no | `extend` | `extend` \| `replace`. `replace` requires a non-empty Markdown body. `replace` is rejected on `antigravity` (agy only appends to its system prompt; use `extend`) and on `devin` (Devin takes no system prompt; Rho sends the instructions ahead of the first prompt), and on `kiro` (Kiro only adds to its system prompt; use `extend`) |
| `model-policy` | enum | no | see model rules | Depends on `runtime` (below) |
| `model` | string | policy-dependent | unset | Non-empty; no whitespace. Rho may use `@alias`. Claude, Antigravity, Devin, and Kiro reject `@alias`; Claude passes the value as the session `model` option, Antigravity sets it as the session `model` option, Devin sets it as the session `devin_version` option (unset runs Devin's own default), Kiro sets it as the session `model` option |
| `provider` | string | no | unset | Non-empty; no whitespace. **Rho only**. Rejected on `claude-cli`, `antigravity`, `devin`, and `kiro` |
| `auth` | string | no | unset | Auth profile id (for example `xai-oauth`, `xai-api-key`). **Rho only**. Rejected on `claude-cli`, `antigravity`, `devin`, `kiro`, and with `model-policy: inherit`. Must be a known profile; when set with `provider`, must be valid for that provider |
| `reasoning` | enum | no | unset (inherit) | Rho: `off` \| `minimal` \| `low` \| `medium` \| `high` \| `xhigh` \| `max`. Claude: `low` \| `medium` \| `high` \| `xhigh` \| `max` only (maps to Claude `effort`). `off` / `minimal` rejected on Claude. Rejected on `antigravity` (runs use agy's default thinking level), `devin`, and `kiro` (set its `effortLevel` under `options`) |
| `fast` | bool | no | `false` | `true` \| `false`. **Rho only**, and requires a pinned model (not `model-policy: inherit`). Turns on fast serving for this agent, independent of the parent's `/fast`. Bind fails when the resolved provider, model, and auth do not support fast mode (Codex GPT-5.6 / supported GPT-6 models, SpaceXSI OAuth `grok-4.7`). For SpaceXSI, pin `auth: xai-oauth`; with `auth` unset bind may select the API-key login |
| `tools` | `all` or string list | no | runtime-specific | See tool vocabulary. Mixing Rho, Claude, and Antigravity names is a parse error. Required and nonempty on `antigravity`. On `devin` only `all` or absent: Devin runs its own tools on its cloud VM. On `kiro` only `all` or absent: the permission mode decides which tools run |
| `inherit_claude_config` | bool | no | `false` | `true` \| `false`. `true` only with `runtime: claude-cli` |
| `starter_hears` | enum | no | `turn_ends` | `turn_ends` \| `reports`. `reports` only with `runtime: rho`. A session another session starts as an agent with `reports` runs on the daemon's turns and tells its starter only what it reports with its `report_to_starter` tool: see [Sessions other sessions start](/daemon#sessions-other-sessions-start). Such an agent is not offered to the `agent` tool |
| `session_model` | enum | no | `started_sessions` | `started_sessions` \| `starter`. `starter` only with `runtime: rho` and no `model` or `reasoning` of its own. A session another session starts as an agent with `starter` opens on its starter's own runtime, model, auth and reasoning, where the starter runs on Rho's loop or Claude Code, rather than the ones chosen for the sessions its starter starts, and keeps it when it reopens. The sessions it starts still open on the chosen runtime, model and reasoning level. A `runtime` or `model` the `new` call names replaces it; a starter that is not loaded, or runs on Antigravity, Devin, or Kiro, leaves it on the chosen runtime and model if it also has `starter_hears: reports`, as `orchestrator` does, and on Rho's loop otherwise |
| `compact_when_quiet` | boolean | no | `false` | `true` only with `runtime: rho`. A session of the agent is [compacted once it is quiet](/configuration/compaction#quiet-sessions), just before the provider's prompt cache runs out, as `lead` and `orchestrator` are |
| `options` | map of strings | no | unset | Indented `id: value` lines under `options:`, one per option. **Claude Code, Antigravity, Devin, and Kiro only**; rejected on `rho`. The agent's own session options, such as Devin's `platform: macos`: see [runtime options](#runtime-options) |

Scalars are plain or single/double quoted. Booleans are only `true` / `false`. Lists use `[a, b]` form (comma-separated). Nested YAML maps/objects are not accepted, except `options`, whose lines are each indented two spaces.

## Model rules by runtime

Model selection depends on `runtime`. Rho can inherit or pin host models. Claude-cli, Antigravity, Devin, and Kiro pass model names through and reject Rho-only fields.

**`runtime: rho` (default)**

| `model-policy` | `model` | `provider` | `auth` | Result |
| --- | --- | --- | --- | --- |
| omitted, no `model` | omitted | omitted | omitted | `inherit` |
| omitted, with `model` | required | optional | optional | treated as `select` |
| `inherit` | must omit | must omit | must omit | keep parent provider/model/auth |
| `prefer` \| `require` \| `select` | required | optional | optional | pin that selection; `@alias` allowed. Unset `auth` keeps a compatible parent auth mode, unless nobody chose the parent's and the model is one only an API key is sure to serve; otherwise it selects an available host login for the target provider, falling back to the provider default when none is available |

The editor's `host` auth choice leaves `auth` unset. For example, a SpaceXSI agent can use your signed-in `xai-oauth` login even when its parent runs on Codex. When switching providers, an account you signed in to goes before an API key. An explicit `auth` pin always wins, even if another login is available.

**`runtime: claude-cli`**

| `model-policy` | `model` | `provider` / `auth` | Result |
| --- | --- | --- | --- |
| omitted / `inherit`, no `model` | omitted | must omit | Claude default model (no `--model`) |
| omitted / `select`, with `model` | required | must omit | pass-through `--model` |
| `prefer` \| `require` | - | - | rejected |
| any | `@...` | - | rejected (no Rho alias resolution) |
| any | any | set | rejected |

**`runtime: antigravity`**

| `model-policy` | `model` | `provider` / `auth` | Result |
| --- | --- | --- | --- |
| omitted / `inherit`, no `model` | omitted | must omit | server default model |
| omitted / `select`, with `model` | required | must omit | session `model` option set before the prompt |
| `prefer` \| `require` | - | - | rejected |
| any | `@...` | - | rejected (no Rho alias resolution) |
| any | any | set | rejected |

Antigravity has no reasoning setting; runs use agy's default thinking level. `model` is an agy model such as `gemini-3.8-flash` or `gemini-4-argon`. A model the server does not offer fails the run before the prompt and lists the offered values.

**`runtime: devin`**

| `model-policy` | `model` | `provider` / `auth` | Result |
| --- | --- | --- | --- |
| omitted / `inherit`, no `model` | omitted | must omit | Devin's default model |
| omitted / `select`, with `model` | required | must omit | session `devin_version` option set before the prompt |
| `prefer` \| `require` | - | - | rejected |
| any | `@...` | - | rejected (no Rho alias resolution) |
| any | any | set | rejected |

Devin has no reasoning setting. `model` is a Devin `devin_version` such as `devin-2-5`. A value Devin does not offer fails the run before the prompt and lists the offered values.

**`runtime: kiro`**

| `model-policy` | `model` | `provider` / `auth` | Result |
| --- | --- | --- | --- |
| omitted / `inherit`, no `model` | omitted | must omit | Kiro's default model |
| omitted / `select`, with `model` | required | must omit | session `model` option set before the prompt |
| `prefer` \| `require` | - | - | rejected |
| any | `@...` | - | rejected (no Rho alias resolution) |
| any | any | set | rejected |

Kiro has no `reasoning` setting: set its `effortLevel` under `options`, with a `model`. A model Kiro does not offer fails the run before the prompt and lists the offered values.

## Runtime options

An agent on `claude-cli`, `antigravity`, `devin`, or `kiro` can set its agent's own session options, the ACP select config options the agent offers, by id:

```markdown
---
description: Builds the macOS app
runtime: devin
options:
  platform: macos
---
```

Each run sets them before its prompt. An option left out keeps the agent's default; Rho sets none it was not given. An option the agent does not offer, or a value it does not take, fails the run before the prompt and lists the values it takes; only Kiro's `effortLevel` is left out instead, on a model without it. The option the runtime's model is (Claude's, Antigravity's and Kiro's `model`, Devin's `devin_version`) is refused at parse, as are Kiro's `mode`, `autopilot` and `contentCollection`, and an option the agent marks as of the model or mode category fails the run before the prompt: set `model`, and the permission mode, instead. A workflow plan freezes the options with the agent. A daemon session opened on such a runtime sets its own instead ([runtime options](/protocol#runtime-options)); `rho/runtime/list` lists the ones a person chooses among those each agent last offered (for Devin, only `platform`; for Kiro, only `effortLevel`), and a definition may still set any option its agent offers.

## Tool vocabulary by runtime

Tool lists are not shared across runtimes. Mixing Rho capability names, Claude tool entries, and Antigravity built-in names is a parse error.

**`runtime: rho`**

| Form | Meaning |
| --- | --- |
| omitted or `tools: all` | all host-supplied Rho capabilities (default) |
| `tools: [name, ...]` | allowlist of Rho capabilities |

Built-in Rho capability names:

```text
advisor
agent
agents
bash
browser
edit
fetch_content
get_search_content
glob
grep
list_dir
powershell
process
pull_requests
questionnaire
read_file
rho
sessions
shell
skill
todo
trigger
ui
web_search
workflow
write
```

Notes:

- `shell` resolves at bind time to the platform shell (`bash` or `powershell`) when that capability is available
- an unknown name makes the file invalid
- the list is a limit, not a requirement: a listed tool that a session can't have, such as `agent` with `--no-subagents`, is left out. What the launch flags or the agent's role take away is logged at `info`: in the daemon's log, or on stderr of a `rho run` with `RHO_LOG=info`
- delegated agents never receive `agent` / `agents` / `advisor` / `trigger` / `workflow`
- `questionnaire` is offered on delegated Rho runs when a parent session can answer
- a workflow node gets what a delegated run gets, without `questionnaire`
- `ui` is offered only to a daemon session whose client draws [surfaces](/tools-workspace#surfaces), never to a delegated run
- `pull_requests` is offered only to a session the daemon runs, except one a T3 Code thread opened, and never to a delegated run
- `browser` is offered only to a session the daemon runs, in a build with the default `browser` feature, and never to a delegated or workflow run

**`runtime: claude-cli`**

| Form | Meaning |
| --- | --- |
| omitted | empty allowlist (no Claude tools) |
| `tools: all` | rejected |
| `tools: [entry, ...]` | Claude Code tool entries |

Each entry must match:

```text
ToolName
ToolName(specifier)
```

| Rule | Detail |
| --- | --- |
| Base name | non-empty; letters, digits, `_`, `-` only |
| Specifier | optional `(...)` with balanced parentheses; may contain spaces and quotes |
| Commas | not allowed inside a specifier (Claude list grammar cannot round-trip them) |
| Membership | parse is open-ended (plugins/MCP may add tools); Rho checks shape, not a fixed catalog. Allow edits, and Auto without a session that can ask you, fail closed at spawn unless every base name is a proven no-prompt Claude built-in for that Rho approval class |
| Examples | `Read`, `Edit`, `Glob`, `Grep`, `Bash(git *)`, `mcp__server__tool` |

Base names feed the Claude `tools` session option. A specifier such as `Bash(git *)` still lists `Bash` there. Every declared entry also goes to `allowedTools`, which runs listed tools without prompting, so Allow edits, and Auto without a session that can ask you, run only when every declared tool is a proven no-prompt Claude built-in for that Rho approval class (read/network names such as `Read`, `Glob`, `Grep`, `WebSearch`). Write, process, specifier, unknown, plugin, and MCP names fail closed. Plan and Bypass still accept any well-shaped name. Claude's own `Task` and `Agent` stay disallowed at spawn, except for a bare `Task` or `Agent` (no specifier) in a run a [daemon](/daemon#subagents) session delegates, which records the subagents they start; workflow agent nodes keep them off.

**`runtime: antigravity`**

| Form | Meaning |
| --- | --- |
| omitted | rejected (`tools` is required) |
| `tools: all` | rejected. agy offers every built-in to an agent without a list |
| `tools: []` | rejected (need at least one built-in) |
| `tools: [name, ...]` | closed allow list, written as the `tools:` of the run's agy custom agent ([Permission modes](/subagents/antigravity#permission-modes)) |

Accepted names (this is the whole set):

```text
read_file
write_file
edit_file
run_command
search_web
```

Deliberately absent: `invoke_subagent`, `define_subagent`, `manage_subagents`, and `send_message` (nested agents outside Rho's run), `schedule` (timers that outlive the run), `ask_question` (no headless answer path), and `generate_image`. agy always adds `manage_task`, which manages the agent's own background commands.

Names from the earlier `agy_acp_server` runtime (`view_file`, `create_file`, `read_url_content`) fail to parse; use `read_file` and `write_file`.

**`runtime: devin`**

| Form | Meaning |
| --- | --- |
| omitted or `tools: all` | every tool Devin runs on its own cloud VM |
| `tools: [name, ...]` | rejected. Rho cannot narrow the tools Devin runs on its VM |

**`runtime: kiro`**

| Form | Meaning |
| --- | --- |
| omitted or `tools: all` | the tools the [permission mode](/subagents/kiro#permission-modes) leaves Kiro |
| `tools: [name, ...]` | rejected. The permission mode decides which of Kiro's tools run |

## Body / prompt semantics

| `prompt` | Body empty | Body non-empty |
| --- | --- | --- |
| `extend` (default) | keep base coding prompt only | append body to base coding prompt |
| `replace` | parse error | body becomes the full system prompt. Rejected on `runtime: antigravity`, `runtime: devin`, and `runtime: kiro` |

An edited body applies to new sessions at once and to a session already running as the agent at its [next compaction](/configuration/compaction#updated-instructions). So does a change from `extend` to `replace`; one from `replace` to `extend` reaches new sessions only.

## JSON Schema (frontmatter)

Machine-readable shape for the frontmatter object after parse. Runtime-specific exclusions (`provider` on Claude, Antigravity, Devin, and Kiro, `tools: all` on Claude and Antigravity, `reasoning` on Antigravity, Devin, and Kiro, `reasoning: off|minimal` on Claude, `prompt: replace` on Antigravity, Devin, and Kiro, and model-policy combinations) are enforced in prose and by the Rho parser beyond plain JSON Schema.

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "https://rho.dev/schemas/agent-definition-frontmatter.json",
  "title": "Rho agent definition frontmatter",
  "type": "object",
  "additionalProperties": false,
  "required": ["description"],
  "properties": {
    "id": {
      "type": "string",
      "minLength": 1,
      "maxLength": 64,
      "pattern": "^[a-z0-9]+(?:-[a-z0-9]+)*$"
    },
    "description": {
      "type": "string",
      "minLength": 1,
      "maxLength": 1024
    },
    "runtime": {
      "type": "string",
      "enum": ["rho", "claude-cli", "antigravity", "devin", "kiro"],
      "default": "rho"
    },
    "prompt": {
      "type": "string",
      "enum": ["extend", "replace"],
      "default": "extend"
    },
    "model-policy": {
      "type": "string",
      "enum": ["inherit", "prefer", "require", "select"]
    },
    "model": {
      "type": "string",
      "minLength": 1,
      "pattern": "^\\S+$"
    },
    "provider": {
      "type": "string",
      "minLength": 1,
      "pattern": "^\\S+$"
    },
    "auth": {
      "type": "string",
      "minLength": 1,
      "pattern": "^\\S+$"
    },
    "reasoning": {
      "type": "string",
      "enum": ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
    },
    "tools": {
      "oneOf": [
        { "const": "all" },
        {
          "type": "array",
          "items": { "type": "string", "minLength": 1 },
          "uniqueItems": true
        }
      ]
    },
    "inherit_claude_config": {
      "type": "boolean",
      "default": false
    },
    "fast": {
      "type": "boolean",
      "default": false
    },
    "starter_hears": {
      "type": "string",
      "enum": ["turn_ends", "reports"],
      "default": "turn_ends"
    },
    "session_model": {
      "type": "string",
      "enum": ["started_sessions", "starter"],
      "default": "started_sessions"
    },
    "compact_when_quiet": {
      "type": "boolean",
      "default": false
    },
    "options": {
      "type": "object",
      "minProperties": 1,
      "additionalProperties": { "type": "string" }
    }
  },
  "allOf": [
    {
      "if": {
        "anyOf": [
          { "not": { "required": ["runtime"] } },
          { "properties": { "runtime": { "const": "rho" } } }
        ]
      },
      "then": { "properties": { "options": false } }
    },
    {
      "if": {
        "properties": { "runtime": { "const": "claude-cli" } },
        "required": ["runtime"]
      },
      "then": {
        "properties": {
          "provider": false,
          "auth": false,
          "fast": false,
          "model-policy": { "enum": ["inherit", "select"] },
          "reasoning": { "enum": ["low", "medium", "high", "xhigh", "max"] },
          "tools": {
            "type": "array",
            "items": { "type": "string", "minLength": 1 }
          },
          "inherit_claude_config": { "type": "boolean" }
        },
        "not": {
          "required": ["model-policy", "model"],
          "properties": {
            "model-policy": { "const": "inherit" },
            "model": true
          }
        }
      }
    },
    {
      "if": {
        "properties": { "runtime": { "const": "antigravity" } },
        "required": ["runtime"]
      },
      "then": {
        "required": ["tools"],
        "properties": {
          "provider": false,
          "auth": false,
          "prompt": { "const": "extend" },
          "model-policy": { "enum": ["inherit", "select"] },
          "reasoning": false,
          "fast": false,
          "inherit_claude_config": false,
          "tools": {
            "type": "array",
            "minItems": 1,
            "uniqueItems": true,
            "items": {
              "type": "string",
              "enum": [
                "read_file",
                "write_file",
                "edit_file",
                "run_command",
                "search_web"
              ]
            }
          }
        },
        "not": {
          "required": ["model-policy", "model"],
          "properties": {
            "model-policy": { "const": "inherit" },
            "model": true
          }
        }
      }
    },
    {
      "if": {
        "properties": { "runtime": { "enum": ["devin", "kiro"] } },
        "required": ["runtime"]
      },
      "then": {
        "properties": {
          "provider": false,
          "auth": false,
          "prompt": { "const": "extend" },
          "model-policy": { "enum": ["inherit", "select"] },
          "reasoning": false,
          "fast": false,
          "inherit_claude_config": false,
          "starter_hears": { "const": "turn_ends" },
          "session_model": { "const": "started_sessions" },
          "compact_when_quiet": { "const": false },
          "tools": { "const": "all" }
        },
        "not": {
          "required": ["model-policy", "model"],
          "properties": {
            "model-policy": { "const": "inherit" },
            "model": true
          }
        }
      }
    },
    {
      "if": {
        "properties": { "model-policy": { "const": "inherit" } },
        "required": ["model-policy"]
      },
      "then": {
        "not": {
          "anyOf": [
            { "required": ["model"] },
            { "required": ["provider"] },
            { "required": ["auth"] },
            { "required": ["fast"] }
          ]
        }
      }
    },
    {
      "if": {
        "properties": {
          "model-policy": { "enum": ["prefer", "require", "select"] }
        },
        "required": ["model-policy"]
      },
      "then": { "required": ["model"] }
    },
    {
      "if": {
        "properties": { "session_model": { "const": "starter" } },
        "required": ["session_model"]
      },
      "then": {
        "properties": {
          "runtime": { "const": "rho" },
          "model-policy": { "const": "inherit" }
        },
        "not": {
          "anyOf": [
            { "required": ["model"] },
            { "required": ["provider"] },
            { "required": ["auth"] },
            { "required": ["fast"] },
            { "required": ["reasoning"] }
          ]
        }
      }
    }
  ]
}
```

## Examples

Rho agent:

```markdown
---
id: security-review
description: Reviews changes for security defects
runtime: rho
model-policy: inherit
reasoning: high
tools: [read_file, list_dir, bash]
---
Review the requested changes. Do not modify files.
```

Rho agent with pinned provider and OAuth auth:

```markdown
---
id: worker
description: Implements delegated tasks
runtime: rho
model-policy: prefer
model: grok-4.7
provider: xai
auth: xai-oauth
reasoning: medium
fast: true
tools: all
---
Complete the delegated task fully before finishing.
```

Claude Code delegated agent:

```markdown
---
id: claude-planner
description: Plans with Claude Code on the user subscription
runtime: claude-cli
model: claude-opus-5
reasoning: high
tools: [Read, Edit, "Bash(git *)"]
inherit_claude_config: false
---
Produce a short plan. Prefer reading before editing.
```

Antigravity delegated agent:

```markdown
---
id: agy-reviewer
description: Reviews with Antigravity on a read and shell allow list
runtime: antigravity
model: gemini-3.8-flash
tools: [read_file, run_command]
---
Review the requested changes. Prefer reading before editing.
```

Unknown fields, values, and tool references make the file invalid, so its agent never executes. Definitions contain no credentials or mutable runtime state. New sessions store a v2 semantic fingerprint over behaviorally relevant fields, including `runtime`, tools, `inherit_claude_config`, and `fast`, `starter_hears: reports`, `session_model: starter`, `compact_when_quiet: true` and `options` when set, not file paths or formatting. Sessions also store the agent's instructions, and resume with the agent's current definition and the instructions their conversation last ran on (see [attachment and artifacts](attachment-and-artifacts.md)).
