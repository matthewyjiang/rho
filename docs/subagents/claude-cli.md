---
title: Claude Code as a runtime
---

Parent: [Agents and delegation](/subagents).

Rho can run an agent on Claude Code instead of its own loop, in two ways: as a delegated agent that a Rho session starts with its `agent` tool, or as a [daemon session](/daemon#external-agent-sessions) of its own. Either way, Claude Code's harness runs the turns on the user's Claude subscription, and Rho shows the run, attaches to it, and cancels it. Model choice and runtime choice stay separate: picking an Anthropic model on the Rho runtime is not the same as `runtime: claude-cli`.

Rho speaks the [Agent Client Protocol](https://agentclientprotocol.com) (ACP) over stdio to [`claude-agent-acp`](https://github.com/agentclientprotocol/claude-agent-acp), the ACP adapter for the Claude Agent SDK. The adapter bundles its own Claude Code CLI, so a separate `claude` install is not needed.

```mermaid
flowchart TD
    parent[Rho parent session] --> agentTool[agent tool]
    client[Rho client or sessions tool] --> session[daemon session, runtime claude-cli]
    agentTool --> claude[claude-agent-acp]
    session --> claude
    claude --> sub[Claude subscription credential]
```

## Subscription workaround

Anthropic does not allow third-party clients to sign in with Claude.ai Free/Pro/Max credentials or to route those plans through their own API stacks. Rho's Anthropic provider path is API-key billing only.

`runtime: claude-cli` is the supported **indirect** way to spend a Claude subscription from Rho: Claude Code (through `claude-agent-acp`) owns sign-in, the agent loop, and plan usage, whether it runs a delegated child or a daemon session. Rho never sees or stores the subscription token. This is not a substitute for Anthropic API access inside Rho's own runtime.

## When this is useful

Use `runtime: claude-cli` when you want that subscription-backed agent inside Rho:

- Use a Claude Pro/Max plan on planning, review, or research without making Claude Code the root harness
- Keep Rho as the orchestrator (fan-out, attach, cancel, session tree) while Claude owns the child loop and credential
- Reuse Claude Code tool names and permission behaviour for a bounded child task
- Open the full Claude transcript later with `claude-agent-acp --cli --resume <session-id>` after Rho finishes the run
- Work with Claude Code in a daemon session of its own that you follow and answer from any Rho client, with some of Rho's tools served to it

Skip this feature when you only need "a subagent on Opus" through Rho's normal provider path (API key or another provider). Set `model:` / `provider:` on a `runtime: rho` agent instead. You do not need Claude Code for that.

Your own `runtime: claude-cli` definitions run as delegated agents, through the `agent` tool; a daemon session picks Claude Code by runtime instead (see [Daemon sessions](#daemon-sessions)). The interactive root and `rho run` root cannot bind `runtime: claude-cli`.

## How to use it

```mermaid
flowchart TD
    install[Install claude-agent-acp] --> login["/login claude-code"]
    login --> def[Write runtime claude-cli agent]
    def --> doctor["/doctor /agents /info"]
    doctor --> launch[Parent agent tool launch]
    launch --> watch[attach cancel resume]
```

1. **Install the adapter** (Rho does not ship it). It needs Node.js:

   ```bash
   npm install -g @agentclientprotocol/claude-agent-acp
   claude-agent-acp --cli --version
   ```

   A frontend such as Rho UI can also have the daemon install it, into `~/.rho/runtimes/claude-agent-acp`, which Rho uses when `PATH` has no adapter. For that copy, updating it, and installing with Bun, see [Claude Code adapter](/installation#claude-code-binary-optional).

2. **Sign in from Rho** so Claude Code stores the subscription credential:

   ```text
   /login claude-code
   ```

   Or open bare `/login`, pick **Anthropic**, then **Claude Code (agent runtime)**. Rho asks you to confirm, then hands the terminal to `claude-agent-acp --cli auth login --claudeai` and never sees or stores the token. Details: [Claude Code runtime sign-in](/authentication-and-models#claude-code-runtime-sign-in).

3. **Write a delegated agent definition** (the built-in `claude-cli` agent runs daemon sessions only). Run `/agents create` or `/create-agent` for a guided questionnaire, or write a file such as `~/.rho/agents/claude-planner.md`:

   ```markdown
   ---
   id: claude-planner
   description: Use Claude Code to plan with an Anthropic model
   runtime: claude-cli
   model: claude-opus-5
   reasoning: high
   tools: [Read, Glob, Grep]
   inherit_claude_config: false
   ---
   Produce a short plan. Prefer reading before editing.
   ```

   Notes:

   - `tools:` uses Claude Code names (`Read`, `Edit`, `Bash(git *)`), not Rho capabilities
   - Omitting `tools` means no tools. There is no `tools: all`
   - `model:` is a Claude model alias such as `opus`, or a full Claude model name. It is not a Rho `@alias`. In `/agents`, the Model row offers the aliases Rho knows (`fable`, `opus`, `sonnet`, `haiku`) plus a Claude Code default row; a definition that pins a full model name keeps its own row
   - optional `reasoning:` maps to Claude `effort` (`low`/`medium`/`high`/`xhigh`/`max`); omit to inherit Claude's default; `off` and `minimal` are rejected
   - optional `options:` sets other select config options the adapter offers, one indented `id: value` per line, before the prompt. Its `model` option is refused at parse and its `mode` option fails the run before the prompt: use `model:` and the permission mode ([runtime options](/subagents/definition-schema#runtime-options))
   - For the `agent` tool, Allow edits, and Auto without a session that can ask you, run only when every `tools:` entry is a proven no-prompt Claude built-in for that Rho approval class and `inherit_claude_config` is false. Claude runs read-only tools and `allowedTools` entries without asking, so specifiers such as `Bash(git *)`, write/process tools, unknown Claude/plugin/MCP names, or inherited Claude settings refuse spawn. See [Permission modes](#permission-modes). In Supervised and Auto, a delegated run asks you in the session that started it. Without a session that can ask you, a Supervised run won’t start.

4. **Confirm setup** in the TUI:

   ```text
   /doctor
   /agents
   /info
   ```

   `/doctor` checks the adapter and auth health. `/agents` shows runtime and Claude tool lists. `/info` opens an overlay with Claude Code ownership wording when signed in.

5. **Delegate from a Rho root session** (interactive or automation parent on `runtime: rho`):

   Ask the parent to call the `agent` tool with `agent_id: claude-planner` and a clear prompt. The call returns a run ID immediately, followed by an automatic completion notification.

6. **Watch, cancel, and resume**: open the run with `/attach` in the TUI, or click its row in the activity rail.

   Attach paints Claude tools with Rho's generic ACP tool cards: the tool kind and title the adapter reports, plus paths and diffs when it sends them.

   `agents` action `message` steers plain text into the running turn; see [Parent messages](#parent-messages). Cancel through the `agents` tool or parent shutdown. When the run finishes, attach and the completion entry may show `runtime_session_id`. Reopen the Claude-side transcript with:

   ```bash
   claude-agent-acp --cli --resume <session-id>
   ```

   `/limits` reads Claude Code `/usage` in print mode when you are signed in (Claude still owns the token) and falls back to last-observed windows if that read fails.

## Daemon sessions

A [daemon session](/daemon#external-agent-sessions) can run on Claude Code: name `claude-cli` as the `runtime` in [`rho/session/new`](/protocol#session-runtimes), or in the `sessions` tool's `new`. Install the adapter and sign in as in steps 1 and 2 above; no definition is needed. The session runs as Rho's built-in `claude-cli` agent, whose `tools:` are `Read`, `Glob`, `Grep`, `Edit`, `Write`, `Bash`, `WebSearch`, `WebFetch` and `TodoWrite`. That id is reserved, and naming one of your own `runtime: claude-cli` agents as a session's `agent` is refused. Each turn is one run of the adapter: the first turn starts a Claude session, and every later turn resumes it, after a daemon restart too, so Claude keeps the conversation. A person's steer, text and images, goes into the running turn as another `session/prompt` once the adapter has answered ACP v2, as 0.114 does; with a v1 adapter, the daemon refuses it with `EngineUnsupported`.

Every Claude Code daemon session is served some of Rho's own tools (see [Execution details](#execution-details)). A session you open yourself is also attended: Claude's asks reach you, and Supervised is offered (see [Permission modes](#permission-modes)). [Sessions a Claude Code or Antigravity agent runs](/daemon#external-agent-sessions) covers the rest: its instructions, modes and models, and what only Rho's own loop does.

### Added directories

From Rho 3.30 on, a daemon session on Claude Code opens with directories beside its own, such as the repositories a lead works across: name them in `additional_directories` of [`rho/session/new`](/protocol#a-session-s-setup)'s `setup`. Rho sends them to the adapter as `additionalDirectories` each time the Claude session opens or resumes, saves them with the session, and tells Claude about them and their `AGENTS.md` files from the first turn. A saved directory that no longer exists is left out. Rho's own tools, and the agents they start, reach them as in a Rho session. An adapter too old to take them fails the turn, which says to update it. Adding a directory to a session that is already open works only on Rho's loop.

Claude Code treats an added directory as it treats the session's own folder. Reads there run without asking, in Supervised too. Supervised asks before every edit and every command that isn't read-only, and Plan allows no edits. A directory's own `.claude` settings, skills and commands load only where the project's do (see [Permission modes](#permission-modes)).

## Leads and workers

A daemon session on Claude Code can also run an agent written for Rho's loop, from the same definition: `lead`, `orchestrator`, `pr-worker` ([Leading a goal](/subagents#leading-a-goal)), or your own version of them. So a whole workstream can run through your Claude subscription. [Session runtimes](/protocol#session-runtimes) says which agents can run there; one that can't is refused before its session opens, with the reason.

To start one, a client names both in `rho/session/new`, `agent: lead` and `runtime: claude-cli`, as an agent does in the `sessions` tool's `new`. The daemon must name `agent_runtimes` in its hello; the `sessions` tool asks you to update Rho on a machine whose daemon doesn't. `rho --agent lead` in a terminal always opens on Rho's loop. A lead that already runs on Rho's loop can [switch to Claude Code](/protocol#context-handoffs) and stays a lead there. The sessions it started keep working, and it hears of them on Claude Code. So do background commands it started with `process`, on Linux and macOS. Its own subagents and workflow runs have to end first, or be stopped; the error says which. On Windows that goes for its background commands too. That works when its old model is out of usage or can't be reached too: Claude then writes the summary, and a message the lead was waiting to send again goes to Claude. It can [switch back to a Rho model](/protocol#context-handoffs) the same way, as can a lead you opened on Claude Code. Rho then goes on from a summary, and its transcript of that time shows the prompts and replies, not Claude's tool calls.

What the sessions of a tree run on, when the `new` that starts them names no runtime or model:

| Session | Runs on |
| --- | --- |
| Orchestrator | Its starter's runtime, model and effort |
| PR worker | The runtime and model [chosen for started sessions](/daemon#sessions-other-sessions-start) |

A lead you open on Claude Code starts with Claude Code as that choice, and you can change it. Trees can mix: a lead on Claude Code can have workers on Rho's loop, and the other way around. On a linked machine, a started session runs on that machine's Rho loop unless the `new` names a runtime.

What differs from Rho's loop:

- **Tools.** Claude's own tools stand in for Rho's, such as `Bash` for `shell`, and Rho serves the listed tools Claude lacks, such as `sessions`, the rarely used ones for scripts alone. A listed tool that neither has there, such as `advisor`, is left out. A note after the agent's instructions gives the names. An agent that reports to its starter also gets `report_to_starter`, which no definition lists. Nothing else the definition leaves out is served. Subagents start with Rho's `agent` tool, when the definition lists `agent`. A definition without `tools:`, such as `pr-worker`, leaves nothing out.
- **Compaction.** When Claude Code compacts its conversation, Rho tells the agent, in the same turn or with its next prompt, to reread the files its instructions name, so a lead reads its brief again.
- **`quiet_handoff`** isn't offered. A lead uses an ordinary `prompt` and ends its turn in one line.
- **Usage limits.** A turn that hits your Claude usage limit fails with Claude's message, and the session's starter hears it. Nothing retries by itself: prompt the session again after the reset.
- Side chat, forking, rewinding and Rho's hooks on Claude's own tools don't work, as in every Claude Code session.

Reports, questions and pull request news work as on Rho's loop, as does a [daemon restart](/daemon#sessions-other-sessions-start).

Permission modes:

| Rho mode | Lead you open | Orchestrators and workers |
| --- | --- | --- |
| Bypass | Works | Works. The few things Claude still asks about wait in that session for you |
| Supervised | Works, and asks you | Works. Approvals wait in that session for you, and its starter isn't told |
| Plan | Works, read only | Works, read only |
| Auto | Claude checks actions | Same. Anything Claude still asks waits in that session for you |
| Allow edits | Refused | Refused |

Allow edits is refused because Claude Code would run some shell commands without asking Rho. A started session opens in the mode its `rho/session/new` names, else the one chosen for the sessions its starter starts, else your config's, never its starter's. The `sessions` tool's `new` names none.

## Quick checklist for delegated runs

| Step | Command or field |
| --- | --- |
| Install | `claude-agent-acp` on `PATH` (`npm install -g @agentclientprotocol/claude-agent-acp`), or Rho's own copy |
| Sign in | `/login claude-code` |
| Define | `runtime: claude-cli` + Claude `tools:` / `model:` |
| Permission mode | Plan or Bypass, or Supervised or Auto from a session that can ask you. Otherwise Auto / Allow edits only with proven no-prompt `tools:` for that Rho class and `inherit_claude_config: false`. Unknown names fail closed |
| Launch | Rho parent `agent` tool |
| Inspect | `/attach`, `/agents`, `/limits` |
| Messaging | `agents` action `message`; steered into the running turn |
| Full Claude transcript | `claude-agent-acp --cli --resume <session-id>` |

## Permission modes

Every run sets its Claude session mode with ACP `session/set_mode`, because the adapter otherwise starts in your Claude `defaultMode`. If the adapter does not offer the mode, refuses the switch or reports leaving it, Rho fails the run rather than choosing another mode.

In a **daemon session**, Auto uses [Claude Code’s `auto` mode](https://code.claude.com/docs/en/permission-modes#eliminate-prompts-with-auto-mode). Claude’s classifier reviews risky actions, including those of its own subagents. Whatever Claude still asks waits for you in that session, even when another session started it. Rho sets no `allowedTools` and loads no user, project or local settings, even with `inherit_claude_config: true`, so hooks and allow rules cannot skip review. Their deny rules are absent too. Managed policy still applies. If Auto fails at startup, check your adapter version, model and organization’s Auto policy.

For a run delegated through the **`agent` tool**:

| Rho mode | Claude mode | Claude settings loaded | Rho's answer to a Claude permission request |
| --- | --- | --- | --- |
| Plan | `plan` | project, or user, project, and local with `inherit_claude_config: true` | reject |
| Bypass | `bypassPermissions` | same as Plan | reject |
| Auto, from a session that can ask you | `auto` | none | ask in the parent session |
| Auto without one, Allow edits | `default` | none | reject |
| Supervised | `default` | none | ask in the parent session; refuse to start without one that can ask |

In Supervised and in an Auto run that can ask you, Claude can use the declared tools, but Rho does not preapprove them. In Supervised, Claude asks before calls outside its own read-only set; in Auto, its classifier reviews risky actions, and only what it still asks reaches you. Even with `inherit_claude_config: true`, Claude loads no settings files. A tool approval names the child and its run, and stays in the parent session if its turn ends. **Allow for session** covers the same tool call title only for this run. A call without a title asks every time. Claude gets a one-time answer, never a saved permission. Delegated runs get none of Claude's own question forms, and no plan exit.

Allow edits, and Auto without a session that can ask you, reproduce Claude's `dontAsk`: read-only tools and `allowedTools` entries run, and anything that would ask is refused. Loading no settings keeps user, project, and local hooks and allow rules from widening the child; org-managed Claude policy still applies. Because Claude runs those tools without asking Rho, these modes also refuse spawn unless every declared tool is a bare built-in proven to stay inside that Rho approval class and `inherit_claude_config` is false. Plan and Bypass keep Claude's own behaviour for those modes (`bypassPermissions` just runs; it is not Claude's classifier `auto`). Under `bypassPermissions`, Claude asks only for its bypass-immune safety checks and explicit `ask` rules, and Rho rejects those, as `claude -p` did.

A [daemon session you open yourself](/daemon#external-agent-sessions) is attended, and you answer what Claude asks instead of Rho rejecting it: Supervised runs Claude's `default` mode, loading no settings files (no allow rules, and so no deny rules or hooks either: you are asked before each tool anyway) and running no declared tool unasked, so Claude asks you before each tool outside its read-only set; Plan loads no settings either and adds `ExitPlanMode` to the declared tools, so Claude can ask you to approve its plan, which moves the session to Supervised; Bypass asks you its bypass-immune checks. Allow edits answers as above.

## Execution details

Rho runs `claude-agent-acp` with no arguments in the project directory. Rho owns the parent tree node; Claude owns the child loop and credential. Each ACP setup step (`initialize`, `session/new`, `session/set_mode`) has a 10 s budget. In a [daemon](/daemon#environment) session, Rho finds `claude-agent-acp` on the `PATH` of the client you prompted from, or else uses [its own copy](/installation#claude-code-binary-optional), and runs it with that client's whole environment, credentials included.

Everything Claude-specific travels in `session/new` `_meta`:

| Field | Behaviour |
| --- | --- |
| `systemPrompt` | For a delegated run, the agent definition body plus the delegated-child communication contract; for a daemon session, the instructions Rho adds for the session, always as `{ "append": ... }` and only when the session starts ([later changes](/daemon#external-agent-sessions) go ahead of the next prompt). `prompt: replace` sends a string, which replaces Claude's system prompt; `prompt: extend` sends `{ "append": ... }`. The prompt never appears on argv |
| `claudeCode.options.tools` | Built-in allowlist: the base Claude tool names from `tools:`. A specifier such as `Bash(git *)` still lists `Bash`. An empty list still restricts, so ambient tools are not inherited |
| `claudeCode.options.allowedTools` | Omitted when you answer approvals. Otherwise, every declared entry from `tools:` (bare names such as `Read` and patterns such as `Bash(git *)`); these run without asking. `Task` and `Agent` are never listed |
| `claudeCode.options.disallowedTools` | `Task` and `Agent`, so Claude nested subagents stay off and fan-out stays under Rho. An agent whose `tools:` declares a bare `Task` or `Agent` is the exception, as a [daemon session](/daemon#subagents)'s own agent or as its subagent, on an adapter that speaks ACP v2 and where Claude loads no Claude settings or runs in Bypass: there `tools` lists `Task` and `Agent` instead and this is unset, since the daemon shows each subagent Claude starts as a job of its own. Outside the daemon a declared `Task` or `Agent` stays off |
| `claudeCode.options.settingSources` | From the [permission mode](#permission-modes) |
| `claudeCode.options.strictMcpConfig` | `true`: MCP servers only from what the session passes |
| `claudeCode.options.maxTurns` | Exact configured step/turn cap from the bound launch data |
| `claudeCode.options.model` | From the agent `model:` field when set, passed through unchanged. Rho also sets `ANTHROPIC_MODEL` to it, because the adapter otherwise takes the session model from your Claude `settings.model`. Omitted when the definition inherits Claude's model. Parent provider/model updates do not overwrite Claude agents |
| `claudeCode.options.effort` | From agent `reasoning:` when set (`low`, `medium`, `high`, `xhigh`, `max`). Omitted when unset so Claude keeps its default |
| `claudeCode.options.promptSuggestions` | `false`: Rho never shows Claude's predicted follow-up prompt |
| `claudeCode.options.persistSession` | Delegated runs and daemon sessions leave it unset, so the session can be resumed. Rho's own one-shot calls, such as a Claude Code advisor, set `false` and leave no session behind |

Rho also sets `MCP_TOOL_TIMEOUT` to the largest value Claude Code accepts, about 24.8 days, so a call to a tool Rho serves Claude over the ACP connection (MCP-over-ACP, server `rho`) waits as long as the tool runs, as Rho's own tool calls do, instead of failing at Claude's default of 60 s.

Claude Code leaves `TodoWrite` out by default, in favor of its `TaskCreate`, `TaskGet`, `TaskList` and `TaskUpdate` tools. So for a definition that lists `TodoWrite` and none of those, such as the built-in `claude-cli`, Rho sets `CLAUDE_CODE_ENABLE_TASKS=0`, which brings it back. Its checklist shows as the session's plan.

A [daemon session that runs on Claude Code](/daemon#external-agent-sessions) is served tools of Rho's: `questionnaire`, `skill`, `codemode`, `tool_search` and others, plus `process`, `agent` and `sessions` when its definition's `tools:` include a bare `Bash`. Rarely used tools, such as `workflow` and the browser tools, Rho's own file and shell tools, and the tools of your [MCP servers](/integrations/mcp#runtime-differences) and OpenAPI sources cost no context: Claude finds them with `tool_search` and calls them from a `codemode` script. Claude's project deny rules and hooks don't see the commands `process` or a script runs; Rho's permission mode and hooks do. It also gets `ui` when the client that opened it draws A2UI surfaces. Each call runs as the session's own tool call, in its permission mode and under your Rho hooks, its approvals and questions reaching you as the session's input requests (including those of its subagents), and shows as the card a Rho session's call of the tool shows, in place of Claude's own card, kept in the session's journal for clients that attach later. A `ui` call shows its surface there, and with `wait` returns the action you take on it. The results of background work those tools start, an action on a surface no call waits on among them, reach Claude by themselves, framed as Rho's background results: steered into a running turn (or sent as a follow-up prompt as it ends), or ahead of your next prompt once the turn has ended. Results that land while the session is idle wake it with a turn Rho starts on its own when the client that opened it takes such turns (`idle_wake: turn`), or when the session reports to its starter, and only then is it served `watch_pull_request`; otherwise they wait for your next prompt. That work keeps the session loaded while it runs, and so does a result waiting for a turn when Rho will wake the session for it. See [Sessions a Claude Code or Antigravity agent runs](/daemon#external-agent-sessions). Claude Code cuts an MCP tool's description past 4,096 characters (`CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH`), so every tool Rho serves keeps its description under that: `ui`'s leaves out the A2UI Express notation, which Rho's instructions for the session carry instead.

Rho speaks ACP v2 to the adapter, and falls back to v1 for an adapter that answers v1. Rho remembers that answer for the adapter's path and version while its process lives, so a daemon starts later runs of the same adapter on v1 at once, one process each; an adapter that then reports another version, such as after an upgrade, is asked for v2 again. The task is the first `session/prompt`. The adapter's log goes to `log.txt` in the run directory. Cancel sends `session/cancel`, and Rho terminates the adapter after the last turn. Success or failure comes from the stop reason that ends the turn (on v2, the session's `idle` state), not the exit code.

### Subagents of a Claude Code session

An agent that a Claude Code session starts with `agent` runs on Claude Code too, through the same subscription and on the model Claude says the session runs on and the effort set for the session, with [Claude's tools in place of Rho's](#leads-and-workers), the session's added directories and your `AGENTS.md` files. The tool's answer names a reasoning level Claude lacks (`off`, `minimal`), which it runs without.

An agent runs elsewhere only when something names where: the `agent` call, the definition or its [`[internal_agents]`](/configuration) entry with a model, or the definition with another `runtime:`. The line `runtime: rho` doesn't, since `/agents` writes it into every Rho agent it saves. A `runtime: claude-cli` definition that names a model keeps it, and one that names an effort keeps that. The answer names the runtime when it isn't the session's.

The call fails, and says why, for an agent Claude Code can't run, rather than run it on another model:

- its definition replaces Rho's prompt or has no instructions, such as `default`
- Claude Code can't keep to the session's permission mode with its tools, such as `Bash` in Allow edits

Name a `model` in the call to run such an agent on Rho.

### Background work

A run the `agent` tool starts on Claude Code is served what a Rho subagent gets: `questionnaire`, `skill`, `codemode`, `tool_search`, `message_parent`, `request_parent_action` and your MCP servers, plus `process` and `sessions` when its `tools:` include a bare `Bash`. It gets no `agent`, `workflow`, `ui`, browser or pull request tools. Its questions, and the approvals its calls need, wait in the session that started it. When it starts a background task, the run stays open after its turn until the result came, which starts its next turn; a `process` service ends with the run. Workflow nodes on Claude Code are served no tools of Rho's.

Claude can leave work running after its turn, such as a Bash command or a subagent started in the background, and starts a turn of its own to report each one as it ends. On ACP v2, a delegated run keeps the adapter running until that work has reported: the turns Claude starts on its own count as the run's turns, and the last one's reply is the run's answer. A turn of a [daemon session that runs on Claude Code](/daemon#external-agent-sessions) does not wait, so the session is free again when the prompted turn ends. Two limits apply, and both are tripwires:

- **Background work budget, 10 minutes** after the prompted turn ends. This is the longest a foreground Bash command may run in Claude Code 2.1.334 (`BASH_MAX_TIMEOUT_MS`, default 600000 ms). When work is still running at that point, such as a dev server that never exits, Rho stops the agent, or once the results of Rho's own background tasks came, if the run still waits for one. A message or result Claude takes starts a new prompted turn, and the budget starts again when it ends. A notice names the budget, its limit and what was still running, and the run keeps the last complete reply.
- **Follow-up wait, 30 seconds** after the last background item ends, for the turn that reports it. Measured against claude-agent-acp 0.114.0, that turn started 0.49 to 0.75 s after the work ended. The run skips the wait for a background command when a tool call of the same turn finished after it ended: Claude Code had handed the work's result to the model's next step, and in 7 of 7 probed turns no report turn followed. Work that ends during the turn's last step, or after the turn, still gets the wait, and was reported every time (6 of 6).

If a turn Claude starts on its own fails, or the adapter exits while Rho waits, the run ends with the reply from before it, plus a notice. A parent message that arrives while Rho waits goes to Claude as the next turn, and cancelling stops the run at once. On ACP v1 the adapter reports no background work of Claude's, so Rho waits only for the results of its own background tasks.

Rho does not check sign-in before a run. When Claude Code is signed out, or its service no longer takes the login, the run fails at the prompt. Rho then says that Claude Code is signed out and which command signs it in; `/login claude-code` does the same. Claude Code may report an ended login as another error, so after a failed run Rho asks `claude-agent-acp --cli auth status` whether anyone is still signed in. It does not where an administrator or an organization manages Claude Code's settings, or where the project's `.claude` settings have an `env` or `apiKeyHelper`, whose credentials the status may miss, nor on macOS while the default Keychain is locked, which would open a password prompt; there you see Claude's own error.

### Parent messages

Parents can message a running Claude-cli child with the `agents` action `message`. Rho steers each message into the running turn, and attach shows it as steered into the running turn: on ACP v2 as another `session/prompt`, which the adapter inserts into the turn it is busy with, and on v1 through `_session/steering`. As when you type into Claude Code mid-turn, a steer interrupts the current response, and a running foreground tool such as Bash moves to the background. When no turn is running or the adapter refuses the steer, the message is sent as the next turn instead. Claude children reach their parent with `message_parent` and `request_parent_action`, as Rho's do.

### Resources

Each delegated run is one adapter process driving the bundled Claude CLI. Measured right after `session/new`, a run used about 330 MB resident under Bun and 380 MB under Node.js.

## Usage, limits, and resume

Per-run turns and cost (from ACP `usage_update.cost`) are stored on `result.json`, along with `runtime_model`, the concrete model the adapter reported. The adapter does not report token counts, so Claude runs have none.

During a run, Rho records the rate-limit windows the adapter reports into the `/limits` cache. `/limits` also runs `claude-agent-acp --cli -p /usage --output-format stream-json --verbose`, which answers without a model turn and saves no session, and reads the `usage_report` it prints: the usage endpoint's rows with their exact reset times. Rho never reads Claude's credential files. If the read fails, `/limits` keeps last-observed windows from a prior claude-cli run.

The report holds only the endpoint's current reply. When the endpoint fails or throttles, it carries no rows, and `/limits` keeps the previous observations instead of showing Claude's last-known numbers as live. Rho does not retry a failed read on its own, and reuses a successful one for one minute.

When a run finishes, `result.json` may include `runtime_session_id`; for `runtime: claude-cli` the ACP session id is the Claude session id. Attach and the parent completion entry show it so you can reopen the full Claude transcript with:

```bash
claude-agent-acp --cli --resume <session-id>
```

Default concurrency is one global pool of 10 delegated runs (`behavior.agent_concurrency` in config). `RHO_AGENT_CONCURRENCY` is no longer read. `/config` → **Agent** → **Concurrent agents** changes the live cap immediately. Claude-cli runs count toward it, and have no cap of their own unless `RHO_CLAUDE_AGENT_CONCURRENCY` sets one, which is always `min(total, claude_cap)`. The highest number either takes is 512. `agent_concurrency = "unlimited"` turns the global cap off and leaves a Claude cap you set on.

## Auth ownership

| Action | Owner |
| --- | --- |
| Sign in | Claude Code via `/login claude-code` (terminal handoff to `claude-agent-acp --cli auth login --claudeai`) |
| Sign out | Claude Code via `/logout claude-code` or `claude-agent-acp --cli auth logout` (global, not Rho-only) |
| Credential storage | Claude Code only, shared with any other Claude Code install. Rho never sees or stores the token |

Rho reads the sign-in with `claude-agent-acp --cli --settings <json> auth status`, whose settings point Claude Code's proxy at a closed port. Left with a network, `auth status` may renew an expired login or, when the service refuses, remove it. Measured on Linux, macOS and Windows with Claude Code 2.1.355, the check then leaves the stored login unchanged. Only settings an administrator manages can undo it.

## Workflows

Workflow plans freeze the resolved `claude-agent-acp` executable with no arguments. Plans made for the earlier `claude -p` runtime refuse to run; plan them again.

## Protocol facts

Recorded 2026-12-03 against claude-agent-acp 0.114.0 on ACP v2 (Agent SDK 0.3.333, bundled Claude Code 2.1.334):

- Every root `state_update` lists background work in `background`: a background command as its `terminal`, a background subagent as its `subagent`. As each one ends, Claude starts a turn of its own (`running`, its reply, then `idle`). The `running` comes with that turn's first output, 0.49 to 0.75 s after the work ended (Haiku, Sonnet and Opus).
- A new session starts in the mode your Claude settings name, which can be `bypassPermissions`. The mode is the `mode` config option, so Rho sets it with `session/set_config_option` and checks the agent reports it before the first prompt.
- A permission ask carries its own `title` and asks about its tool call as its `subject`. A tool call names its tool in `name`, where v1 put it in `_meta.claudeCode.toolName`.
- AskUserQuestion is offered only to a client that advertises form elicitation, which Rho does for a session a person attends.
- A `session/prompt` sent while a turn runs is inserted into that turn and answered once inserted, and the turn's one `idle` ends both.

Recorded 2026-11-04 against claude-agent-acp 0.100.0 (Agent SDK 0.3.316, bundled Claude Code 2.1.316):

- `_meta.claudeCode.options` reaches the Agent SDK unchanged, and `_meta.systemPrompt` replaces or extends the system prompt.
- The starting mode follows your Claude `defaultMode`. In `default` with no settings loaded, Claude runs read-only tools itself and asks the client for anything else.
- `_session/steering` injects a message into the running turn and declines when no turn is running.
- Rate limits arrive as `usage_update._meta["_claude/rateLimit"]`, and the model as `_meta["_claude/model"]`.
- An expired login still reports an account in `_auth/status_update` and fails only at `session/prompt`; `claude-agent-acp --cli auth status` is the reliable check.
