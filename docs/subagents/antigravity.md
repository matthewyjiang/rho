---
title: Google Antigravity as a runtime
---

Parent: [Agents and delegation](/subagents).

Rho can run an agent on Google Antigravity's `agy` CLI instead of its own loop, in two ways: as a delegated agent that a Rho session starts with its `agent` tool, or as a [daemon session](/daemon#external-agent-sessions) of its own. Either way, Antigravity's harness runs the turns on Gemini models with agy's own Google sign-in, and Rho shows the run, attaches to it, and cancels it. Model choice and runtime choice stay separate: `runtime: antigravity` is not a Rho provider.

Requires agy 1.5.0 or later. Rho speaks the [Agent Client Protocol](https://agentclientprotocol.com) (ACP) to `agy acp` over stdio.

```mermaid
flowchart TD
    parent[Rho parent session] --> agentTool[agent tool]
    client[Rho client or sessions tool] --> session[daemon session, runtime antigravity]
    agentTool --> agy[agy acp]
    session --> agy
    agy --> sub[agy Google sign-in]
```

## When this is useful

Use `runtime: antigravity` when you want a Gemini-backed Antigravity agent inside Rho:

- Keep Rho as the orchestrator (fan-out, attach, cancel, session tree) while Antigravity owns the child loop and sign-in
- Give the child a closed tool allow list that agy itself enforces, and run it as a read-and-plan child (Plan) or a worker (Bypass)
- Steer a running child with follow-up messages, which reach it in the turn it is working on
- Work with Antigravity in a daemon session of its own that you follow from any Rho client

Your own `runtime: antigravity` definitions run as delegated agents, through the `agent` tool; a daemon session picks Antigravity by runtime instead (see [Daemon sessions](#daemon-sessions)). The interactive root and `rho run` root cannot bind `runtime: antigravity`.

## How to use it

```mermaid
flowchart TD
    install[Install agy 1.5.0+] --> login["/login antigravity"]
    login --> def[Write runtime antigravity agent]
    def --> launch[Parent agent tool launch]
    launch --> watch[attach cancel]
```

1. **Install agy** from [Google's releases](https://github.com/google-antigravity/antigravity-cli/releases) and put it on `PATH`. Update an older copy with `agy update`. Rho does not ship or install it.

2. **Sign in** from the TUI or the shell:

   ```text
   /login antigravity
   ```

   ```bash
   rho login antigravity
   ```

   Both hand the terminal to `agy acp --login`, which prints a Google sign-in link and asks for the code or the address of the page the browser lands on, so it also works over SSH. The sign-in is agy's own and is shared with the agy CLI: if you already use `agy`, you are already signed in. Rho never stores or reads the token. To sign out, use `/logout` in agy.

   Confirm with `/doctor` (or `rho doctor`): the `agy` row under Runtimes shows the version and sign-in state, and warns when agy is older than 1.5.0. `/info` shows the same under External runtimes. Both run `agy --version` and `agy models`.

3. **Write a delegated agent definition**, for example `~/.rho/agents/agy-reviewer.md`:

   ```markdown
   ---
   id: agy-reviewer
   description: Review changes with Antigravity on Gemini
   runtime: antigravity
   model: gemini-3.8-flash
   tools: [read_file, run_command]
   ---
   Review the requested changes. Prefer reading before editing.
   ```

   Notes:

   - `tools:` is required: a nonempty list of `read_file`, `write_file`, `edit_file`, `run_command`, and `search_web` ([vocabulary](/subagents/definition-schema#tool-vocabulary-by-runtime)). agy builds the child with only those built-ins, plus `manage_task` (which agy always adds). Subagent, scheduling, and question built-ins are not available.
   - `model:` is an Antigravity model (for example `gemini-4-argon` or `gemini-3.8-flash`). Rho sets it as the session's `model` option; a value the server does not offer fails the run before the prompt, listing the offered values. Omit it to keep agy's default.
   - There is no `reasoning:` field. Runs use agy's default thinking level.
   - Optional `options:` sets other select config options agy offers, one indented `id: value` per line, before the prompt; its `model` option is refused, as `model:` sets it ([runtime options](/subagents/definition-schema#runtime-options)).
   - `prompt: replace` is rejected: agy only appends to its own system prompt. Use `extend`: the body is appended to agy's system prompt (`_meta.antigravity.systemPrompt.append`) when the session starts and again when it resumes.

4. **Delegate from a Rho root session** through the `agent` tool. The call returns a run ID immediately, followed by an automatic completion notification.

5. **Watch and cancel** with `/attach` in the TUI or a click on the run's activity-rail row. `agents` action `message` reaches a running child in its current turn ([Messages mid-turn](#messages-mid-turn)).

## Messages mid-turn {#messages-mid-turn}

A message to a running Antigravity agent joins the turn it is working on: yours from any Rho client, another session's `prompt`, and a parent's `agents` action `message`. agy reads it when its current step ends, such as the command it is running. A session also takes images this way.

agy speaks ACP v1, and takes the message as another `session/prompt`. It answers the earlier prompt at once and goes on working, so Rho ends the turn when agy has answered the last prompt. If agy refuses the message, Rho sends it as the next turn. Every agy that Rho runs (1.5.0 or later) works this way.

## Daemon sessions

A [daemon session](/daemon#external-agent-sessions) can run on Antigravity: name `antigravity` as the `runtime` in [`rho/session/new`](/protocol#session-runtimes), or in the `sessions` tool's `new`. Install agy and sign in as in steps 1 and 2 above; no definition is needed. The session runs as Rho's built-in `antigravity` agent, whose `tools:` are `read_file`, `write_file`, `edit_file`, `run_command` and `search_web`. That id is reserved, and naming one of your own `runtime: antigravity` agents as a session's `agent` is refused. Each turn is one run of `agy acp`: the first turn starts an agy session, and every later turn resumes it, after a daemon restart too, so agy keeps the conversation. The [permission modes](#permission-modes) below apply to it as to a delegated run, so a session whose mode is Auto, Allow edits, or Supervised fails to open. Rho also serves it some of its own tools, such as `questionnaire` and `agent` ([Execution details](#execution-details)). [Sessions a Claude Code or Antigravity agent runs](/daemon#external-agent-sessions) covers the rest: its instructions, modes and models, and what only Rho's own loop does.

## Permission modes

Each run writes an agy custom agent whose `tools:` is the run's allow list, and starts agy with it. agy enforces the list: a tool outside it does not exist for the model.

| Rho mode | Tools kept | agy session |
| --- | --- | --- |
| Plan | read-only (`read_file`); a list without one is refused | mode `plan`, where the agent reads and writes a plan; Rho rejects every permission request agy sends |
| Bypass | every declared tool | mode `default`; a permission request is approved once when a kept tool covers it (a command needs `run_command`), otherwise rejected |
| Auto, Allow edits, Supervised | - | refused (`antigravity agents run only in Plan or Bypass`): Rho cannot ask a human to approve an Antigravity tool call |

Bypass runs whatever the kept tools allow, inside or outside the workspace, just like a shell tool on any other runtime. In agy 1.5.0, agy asks before every command, while workspace edits and web search run without asking. If agy leaves the mode Rho set, Rho fails the run.

agy falls back to its default agent, with every built-in, when it does not take the named one, and says so only in its log. So Rho has agy log to `agy-server.log` in the run's directory and reads it before sending the prompt: a run whose agent agy did not take fails, and so does one whose log does not show the session opening. With a Google sign-in, Google decides whether agy offers custom agents; where it does not, Rho runs no Antigravity agent. agy keeps a conversation on the agent it started with, so a daemon session continues only a conversation Rho saw start on its own agent. It also keeps the tools of the mode it started in: one started in Plan stays read-only in Bypass, and one started in Bypass still shows agy its other tools in Plan, where Rho rejects every permission request. One started before Rho 3.30 fails with `conversation_not_restored`: its transcript stays, and you go on in a new session.

agy's `default` mode also honors your agy `toolPermission` setting, which can approve every tool without asking Rho. So Rho runs `agy acp --cli_dir_name rho`, which reads settings from `~/.gemini/antigravity-cli/rho/` instead of your `~/.gemini/antigravity-cli/settings.json`, while keeping your sign-in. Project and shared Antigravity configuration under `~/.gemini/config/` still applies: hooks run, and a command a project permission already allows never reaches Rho as a request, even in Plan.

The MCP servers of your agy config and plugins are not available to these runs: the agent Rho writes sets `inheritMcp: false`. agy still starts them, but the agent can't use their tools or resources. The servers in Rho's config reach a daemon session, and a run the `agent` tool starts, through [the tools Rho serves it](/integrations/mcp#runtime-differences).

## Quick checklist for delegated runs

| Step | Command or field |
| --- | --- |
| Install | agy 1.5.0+ on `PATH` (`agy update`) |
| Sign in | `/login antigravity` or `rho login antigravity` |
| Check | `/doctor` or `rho doctor` (`agy` row), `/info` |
| Define | `runtime: antigravity` + `tools:` + optional `model:` |
| Permission mode | Plan or Bypass only |
| Launch | Rho parent `agent` tool |
| Messaging | `agents` action `message`; [joins the running turn](#messages-mid-turn) |
| Inspect | `/attach` |

## Execution details

Rho runs `agy acp --cli_dir_name rho --log-file <run>/agy-server.log --add-dir <run>/agy --agent rho-run-<random>` in the workspace. agy 1.5.0 finds custom agents only in `.agents/agents/` under a workspace root, its global config, or a plugin, so each run writes `<run>/agy/.agents/agents/rho-run-<random>.md` under its own run directory and adds that folder to the workspace. Your project and agy configuration are untouched; the child can see the added folder, which holds only that file. The random name keeps a project's own `.agents/agents/` from supplying the agent. Its `initialize` identifies it as `rho` in `clientInfo` and advertises no client filesystem or terminal capabilities. Each ACP setup step (`initialize`, `session/new`, `session/set_mode`, `session/set_config_option`) has a 10 s budget; measured with agy 1.5.0, `initialize` took under 0.1 s and `session/new` about 1.5 s.

Rho never calls ACP `authenticate` during a run. A signed-out agy fails `session/new`, and Rho says that Antigravity is signed out and which command signs it in; `/login antigravity` does the same.

The TUI's `/limits` runs `agy usage --json` (agy 1.5.22 or later) whenever `agy` is on `PATH`, and shows each model group's 5-hour and weekly quota left with its reset time. An older agy shows the section as unavailable. Measured with agy 1.5.22, the call took about 1.2 s.

In a [daemon](/daemon#environment) session, Rho finds `agy` on the `PATH` of the client you prompted from and runs it with that client's whole environment, credentials included.

A [daemon session](/daemon#external-agent-sessions) on Antigravity also serves agy Rho's own tools (`mcp_rho_<name>`, such as `mcp_rho_questionnaire`): a few directly, among them `fetch_content` and `todo`, which agy has no counterpart for, and the rest through [`codemode`](/tools-workspace/codemode). agy (ACP server 1.5.21) takes no MCP server over its ACP connection, so each turn declares a stdio server `rho` on `session/new`, `session/resume` or `session/load`, whose command is `rho __session-tools <endpoint>`, and lists `rho` in the run's agent's `mcpServers:`, so the agent gets that server and not your own. That process only relays to the turn's private endpoint, after the turn's 256-bit token, which the declaration passes in its environment. agy asks permission before every MCP call (kind `other`), in `plan` too; Rho approves those asks for its own tools, whose calls Rho's policy decides in the session's mode. agy cuts any MCP call off after 3 minutes, whatever progress it reports, so a call still running after 150 s answers that it is still running, with an id, and the `await` tool waits for it up to 150 s at a time. The run's end stops the call, its card showing interrupted. One run can hold more than one agy turn, as when background results come too late for one and go as the next prompt, so the answer tells agy to await the call until it returns before ending its turn, since a call left running then may be stopped. At most 16 such calls may run at once; a call past that answers so. When another session started this one, its turn shares the [agent budget](/daemon#sessions-other-sessions-start): it gives its slot back only while it waits for sessions or subagents it started, or for a person to answer an approval or question one of Rho's tools asks, and agy waits in a call of Rho's tools or in an `await`, with no tool call of its own in progress, and takes a slot back, in line, before each answer goes back to agy, a still-running answer included, since agy goes on while that call runs. An answer still waiting for a slot 165 s after its call arrived goes back anyway, inside agy's 3-minute limit, and the turn runs over the budget until a later answer finds a slot free, its answers waiting in no line meanwhile: the daemon logs a warning naming `behavior.agent_concurrency` and its limit, and the turn's transcript says so, once until the turn has a slot again. agy kept a 20,000-character MCP tool description whole, so the served descriptions reach it uncut.

A run the `agent` tool starts on Antigravity is served Rho's tools the same way, `await` included, but only what a Rho subagent gets: `questionnaire`, `skill`, `codemode`, `tool_search`, `message_parent`, `request_parent_action`, `todo` and your MCP servers, plus `process` and `sessions` when its `tools:` include `run_command`, and `fetch_content` when they include `search_web` as well. It gets no `agent`, `workflow`, `ui`, browser or pull request tools. Its questions, and the approvals Rho's tools need, wait in the session that started it. When it starts a background task, the run stays open after its turn until the result came, which starts its next turn; a `process` service ends with the run. Workflow nodes on Antigravity are served no tools of Rho's.

### Subagents of an Antigravity session

An agent that an Antigravity session starts with `agent` runs on Antigravity too, on the model agy says the session runs on. agy's own tools stand in for the ones its definition lists, and the rest are Rho's:

| Listed | On Antigravity |
| --- | --- |
| `read_file`, `edit`, `write`, `shell`, `web_search` | agy's `read_file`, `edit_file`, `write_file`, `run_command` and `search_web` |
| `grep`, `glob`, `list_dir` | Rho's, from a [`codemode`](/tools-workspace/codemode) script, in Plan too |
| `fetch_content`, `todo`, `skill`, `process` and others | Rho's |

agy's models carry their own reasoning level, so an agent's `reasoning:` doesn't apply. The `agent` tool's answer names it, and in Plan a listed `web_search`, which agy may not use there.

An agent runs elsewhere only when the call or its definition names a model, or the definition another `runtime:`. The call fails, and says why, for an agent agy can't run: one that replaces Rho's prompt or has no instructions, or that lists none of agy's tools (in Plan, `read_file`). Name a `model` in the call to run such an agent on Rho.

From 1.5.26, agy lazily loads the tools of a server its client declares and calls them through its own `call_mcp_tool`, which Rho does not recognize as a call of its tools. So each turn that serves them also sends `_meta.antigravity.eagerMcpServers: ["rho"]` on `session/new`, `session/resume` or `session/load`, and agy names them `mcp_rho_<name>` as before. agy does not keep the setting with the session, so every turn sends it.

Cancel sends `session/cancel`. Rho always terminates `agy acp` after the last turn. A delegated run records the ACP session id, but there is no resume command; a daemon session resumes it itself on its next turn.

Workflow plans freeze the resolved `agy` executable and the kept tools. Plans made for the earlier `agy_acp_server` runtime refuse to resume; plan them again.
