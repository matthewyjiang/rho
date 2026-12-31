---
name: rho-agent-creator
description: Create a new Rho agent through a guided questionnaire.
disable-model-invocation: true
---

# Rho agent creator

Gather missing choices with `questionnaire`, draft, confirm, `write`, and verify with `rho(action="agents")`. Skip anything already given.

Create a file for a repeatable role with its own prompt, tools, reasoning, or external runtime. Skip it for one call on another model (pass `model` to `agent`), an external daemon session (built-ins `claude-cli`, `antigravity`, `devin`, `kiro` run those directly), or an existing built-in (`explorer`, `reviewer`, `worker`, `lead`, `orchestrator`, `pr-worker`).

## 1. Where it goes

Call `rho(action="agents")` via `codemode` for absolute `dirs` (`write` does not expand `~`) and file-backed agents (built-ins and reserved IDs are omitted).
- `dirs`: `agents_home` (`~/.agents/agents`), `rho_home` (`~/.rho/agents`), or `project` (`<project-root>/.agents/agents`, needs `RHO_TRUST_PROJECT_AGENTS=1`; null when untrusted).
- `id`: 1-64 lowercase ASCII letters, digits, single hyphens (`<id>.md`; defaults to stem). Never reuse runtime IDs or `session-title`, `advisor`, `permission-classifier`, `compaction`, `prompt-suggestion`.

## 2. Frontmatter fields

Unknown keys or invalid values invalidate the file; omit unused optional fields.
- `description` (required, 1-1024 chars), `runtime` (`rho` default, `claude-cli`, `antigravity`, `devin` preview, `kiro` preview; `cursor` removed), `prompt` (`extend` default, or `replace` on `rho`/`claude-cli` with non-empty body).
- `model-policy` & `model`: `rho` takes `inherit`|`prefer`|`require`|`select` and `@alias`; external runtimes take omitted, `inherit` (no `model`), or `select` (pass-through `model`, no `@alias`).
- `provider`, `auth`, `fast` (`bool`, pinned fast-capable model; ignores parent `/fast`): `rho` only, never with `inherit`.
- `reasoning`: `rho` `off`|`minimal`|`low`|`medium`|`high`|`xhigh`|`max`; `claude-cli` `low`..`max`; rejected on `antigravity`/`devin`/`kiro`.
- `inherit_claude_config` (`bool`, default `false`, `claude-cli` Plan/Bypass only); `options` (indented `id: value`, external only; never the model option or Kiro `mode`/`autopilot`/`contentCollection`).
- `rho` session fields (see schema docs): `starter_hears`, `session_model`, `compact_when_quiet`.

## 3. Runtimes, tools, and traps

Tool vocabularies never mix. In a Claude Code session, a subagent inherits the session's runtime and model: `runtime: rho` alone does **not** keep an agent on Rho — a `model:` does. Custom external-runtime files are delegated/workflow only, not interactive or `rho run` roots.

- `rho`: `tools: all` (default) or subset of `advisor`, `agent`, `agents`, `bash`, `browser`, `edit`, `fetch_content`, `get_search_content`, `glob`, `grep`, `list_dir`, `powershell`, `process`, `pull_requests`, `questionnaire`, `read_file`, `rho`, `sessions`, `shell`, `skill`, `todo`, `trigger`, `ui`, `web_search`, `workflow`, `write`. Role-unavailable tools drop at bind.
- `claude-cli`: `claude-agent-acp`, `/login claude-code`. `tools:` uses Claude entries (`Read`, `Edit`, `Glob`, `Grep`, `Bash(git *)`; no commas; omitted = none; `all` rejected). Subagents also get Rho's tools (`process`/`sessions` with bare `Bash`). Plan, Bypass, or attended Supervised/Auto; unattended Auto/Allow edits need proven no-prompt built-ins and `inherit_claude_config: false`.
- `antigravity`: `agy` 1.5.0+, `/login antigravity`, Plan/Bypass only. `tools:` required nonempty subset of `read_file`, `write_file`, `edit_file`, `run_command`, `search_web` (Plan keeps `read_file`). Takes messages mid-turn.
- `devin` (preview): `devin`, `/login devin`, Bypass only, clean pushed branch, uses quota; `tools:` omitted or `all`; `options:` e.g. `platform`, `repos`, `org_id`.
- `kiro` (preview): `kiro-cli` (3.9.0+ for Plan/Supervised), `/login kiro`, Plan/Bypass delegated; `tools:` omitted or `all`; `options:` `effortLevel` with a model.

**Models:** never guess versioned IDs. For `rho`, check `/model`, `/agents`, `rho(action="info")`, or `rho(action="settings", category="models")`. For external runtimes, omit `model` or use what the user named (`claude-cli`: `opus`/`sonnet`/`haiku`/`fable`; `antigravity`: `agy models`; unsupported values fail before the prompt listing offered ones).

## 4. Examples

```markdown
---
id: focused-reviewer
description: Reviews diffs for bugs and regressions. Not for editing.
model-policy: inherit
reasoning: medium
tools: [read_file, grep, glob]
---

Review the changes and report findings with file and line references. Do not edit files.
```

```markdown
---
id: claude-planner
description: Plans changes on Claude Code. Delegated only.
runtime: claude-cli
model: sonnet
reasoning: high
tools: [Read, Glob, Grep]
---

Inspect relevant files and return a concise, self-contained plan.
```

## 5. Write and verify

1. `read_file` `<dir>/<id>.md` first. If it exists, show what is there and ask explicitly before replacing it — always, whether `agents` lists it or not.
2. Show the target path and full text, confirm with `questionnaire`, then `write` the file.
3. Call `rho(action="agents")` again and check the exact written path:
   - Under `agents`: verified.
   - Under `invalid`: fix `field`, rewrite, and recheck (leave pre-existing invalid files alone).
   - Missing from both: a higher-precedence file or built-in with that ID wins. Tell the user which one wins and offer another ID or location instead of reporting success.
4. Once verified, report the path. Each `agent` call rereads disk (a new session or `/agents` save refreshes the advertised list). Remind external-runtime users of CLI install, `/login <runtime>`, `/doctor`, `/attach`, and project users of `RHO_TRUST_PROJECT_AGENTS=1`.

Docs: `https://matthewyjiang.github.io/rho/subagents/definition-schema`, `https://matthewyjiang.github.io/rho/subagents/claude-cli`, `https://matthewyjiang.github.io/rho/subagents/antigravity`, `https://matthewyjiang.github.io/rho/subagents/devin`, `https://matthewyjiang.github.io/rho/subagents/kiro`.
