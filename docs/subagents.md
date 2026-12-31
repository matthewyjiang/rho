---
title: Agents and delegation
---

Orchestrate agents across providers from one Rho parent session. Each agent can bind its own provider and model on the Rho runtime, or hand a delegated child to the [Claude Code runtime](/subagents/claude-cli) so it can use your Claude subscription while Rho keeps fan-out, attach, cancel, and the session tree.

Rho uses one agent definition model for interactive sessions, `rho run`, and delegated work. The built-in catalog contains:

- `bot` - the machine's [bot](/bot); Rho starts it, one session for each place it talks in
- `default` - standard root coding-agent behavior
- `explorer` - fast read-only investigation
- `lead` - takes a goal to merged pull requests by running other sessions; see [Leading a goal](#leading-a-goal)
- `orchestrator` - coordinates investigations and any resulting pull requests for the session that started it; see [Leading a goal](#leading-a-goal)
- `pr-worker` - owns one change and its pull request for the session that started it; see [Leading a goal](#leading-a-goal)
- `reviewer` - code review and verification; it can run shell commands (diffs, targeted tests) but is instructed never to change code or repository state
- `worker` - independent implementation

The reviewer's shell commands follow the [permission mode](/configuration/permissions). Bypass runs them unchecked, so only the reviewer's instructions keep it from changing code or repository state. In a daemon session, the reviewer asks you before running a command that needs approval. Auto uses its own classifier first. Plan still denies commands. Workflow agents differ: an interactive `rho workflow run` asks in the terminal under Allow edits and Supervised, and Plan still denies them. Because it has a shell, `reviewer` cannot back a `read_only` workflow node; use `explorer` or a workflow-local agent there.

Select an agent at startup:

```bash
rho --agent reviewer
rho run --agent worker "address the issue"
```

Agent switching within an active session is intentionally unsupported.

Unknown frontmatter keys and invalid values make a definition invalid. Rho skips that file and lists it in `/agents`; the rest of the catalog still loads. The field contract is on [definition schema](/subagents/definition-schema). Runtimes and attachment are on [Claude Code](/subagents/claude-cli), [Antigravity](/subagents/antigravity), and [attachment and artifacts](/subagents/attachment-and-artifacts).

Use `/agents create` or `/create-agent` to define an agent through a guided questionnaire. Use bare `/agents` to inspect the loaded catalog. Press Enter on an internal agent, or on a Rho-runtime agent from an [Agent Plugin](/integrations/plugins#plugin-agent-models), to set its model override. Press Enter on an agent loaded from `~/.rho/agents` or a trusted project `.agents/agents` directory to edit its definition, or press Delete to remove it after confirmation. Frontmatter fields use structured TUI controls, while the prompt body opens in `$VISUAL` or `$EDITOR`. Review the draft and choose **Save** to validate and write the source file. Agents loaded from `~/.agents/agents`, Agent Plugins, workflows, and built-ins remain read-only; press Enter on one to read its full prompt. A Rho-runtime plugin agent shows its full prompt in the detail pane instead, since Enter sets its model.

```mermaid
flowchart TD
    root[Root session agent] --> bg[Agent tool starts background run]
    bg --> id[Run id immediately]
    id --> done[Completion at next safe runtime boundary]
```

Edits take effect without rewriting the conversation. Each `agent` call reloads definitions from disk, so the next launch uses the latest prompt, model, reasoning, runtime, and tools. Already-running delegated agents and the root session keep their configuration. Prior messages, the system prompt, and the original tool schema never change.

The `agent` tool advertises only agent IDs and descriptions. After saving or deleting an agent in `/agents`, or through the daemon's [`rho/agents/file/*`](/protocol#agents) as a settings app does, Rho compares that advertised list, plus any earlier corrections, with the current definitions. If any agent became available or unavailable, or changed its description, Rho appends one correction listing those changes. The correction includes changes made by editing files outside `/agents` since the last correction. External edits never append a correction on their own, and edits to fields that are not advertised append nothing.

## Definition files

Agent definitions are Markdown with strict frontmatter. The Markdown body extends the base coding prompt by default:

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

### Discovery order

```mermaid
flowchart TD
    builtins[Built-in catalog] --> plugins["Agent Plugin agents: user, then project"]
    plugins --> userAgents["~/.agents/agents"]
    userAgents --> rhoAgents["~/.rho/agents"]
    rhoAgents --> project["project .agents/agents if trusted"]
    project --> catalog[Loaded catalog]
```

Definitions are discovered deterministically from built-ins, [Agent Plugins](/integrations/plugins#agents), `~/.agents/agents`, `~/.rho/agents`, and trusted project `.agents/agents` directories, with later sources taking precedence. Project definitions are ignored unless `RHO_TRUST_PROJECT_AGENTS=1`, so an untrusted checkout cannot affect prompts, models, or tools. Project plugin agents follow plugin trust (`RHO_TRUST_PROJECT_PLUGINS=1`) instead. Plugin agents cannot use built-in agent IDs. Duplicate IDs within one precedence level are errors. The file name supplies `id` when the field is omitted.

For the full value set, constraints, and defaults, see [Agent definition schema](/subagents/definition-schema).

### Quick field summary

| Field | Required | Meaning |
| --- | --- | --- |
| `id` | no | Stable lowercase identifier; defaults to the file name |
| `description` | yes | Description shown by the `agent` tool |
| `runtime` | no | Execution harness: `rho` (default), `claude-cli`, `antigravity`, `devin` ([a preview](/subagents/devin)), or `kiro` ([a preview](/subagents/kiro)) |
| `prompt` | no | `extend` (default) or `replace` (`rho` and `claude-cli` only; rejected on `antigravity`, `devin`, and `kiro`) |
| `model-policy` | no | For `runtime: rho`: `inherit`, `prefer`, `require`, or `select`. For external runtimes: omit, `inherit` (no `model`), or `select` (with `model`) |
| `model` | policy-dependent | Model selected by non-inherit policies. On `runtime: rho`, use `@name` to reference a [model alias](/configuration#model-aliases). On external runtimes, the value is passed through to the harness (Rho `@alias` references are rejected) |
| `provider` | no | Provider selected with the model. Valid only for `runtime: rho`; rejected on external runtimes |
| `auth` | no | Auth profile id (for example `xai-oauth`, `xai-api-key`). Valid only for `runtime: rho` with a pinned model; rejected with `inherit` or on external runtimes |
| `fast` | no | `runtime: rho` with a pinned model only. `true` turns on fast serving for this agent at a higher credit rate. Subagents never inherit the parent's `/fast`; without `fast: true` they run at standard speed. Launch fails when the bound model cannot use fast mode |
| `reasoning` | no | For `runtime: rho`: `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, or `max`. For `runtime: claude-cli`: maps to Claude `effort` as `low`, `medium`, `high`, `xhigh`, or `max` (`off` and `minimal` rejected). Rejected on `antigravity`, `devin`, and `kiro` (set Kiro's `effortLevel` under `options`) |
| `tools` | no | Tool allowlist. Vocabulary depends on `runtime` (see [definition schema](/subagents/definition-schema)). It does not hold [MCP and OpenAPI tools](/integrations/mcp#what-holds-these-tools) |
| `inherit_claude_config` | no | `true` or `false` (default). Opt in only with `runtime: claude-cli` to load the user's full Claude settings (`user,project,local`). Default stays closed |
| `starter_hears` | no | `turn_ends` (default) or `reports`, with `runtime: rho` only. With `reports`, a session another session starts as this agent runs on the daemon's turns, so it works on its own between prompts, and tells its starter only what it reports with its `report_to_starter` tool: see [Sessions other sessions start](/daemon#sessions-other-sessions-start). Such an agent runs only as a started session and is not offered to the `agent` tool |
| `options` | no | For `runtime: claude-cli`, `antigravity`, `devin`, or `kiro`: the agent's own session options, one indented `id: value` per line, such as Devin's `platform: macos` ([runtime options](/subagents/definition-schema#runtime-options)) |
| `session_model` | no | `started_sessions` (default) or `starter`, with `runtime: rho` and no `model` or `reasoning` of its own. With `starter`, a session another session starts as this agent opens on its starter's own runtime, model and reasoning, on Rho's loop or Claude Code, instead of the ones chosen for the sessions its starter starts |
| `compact_when_quiet` | no | `true` or `false` (default), with `runtime: rho` only. With `true`, a session of this agent is [compacted once it is quiet](/configuration/compaction#quiet-sessions), just before the provider's prompt cache runs out |

## Leading a goal

`lead` is a session's own agent, like `default`: start it with `rho --agent lead` or a client that opens sessions as an agent. The built-in one is not offered to the `agent` tool. It does not write code. It delegates whole goals before deciding how many pull requests they need. It hands each workstream to one [session](/daemon#sessions-other-sessions-start) and asks you for the decisions it was not given.

- Only a change already scoped to one well-defined pull request goes directly to a `pr-worker`, in a worktree of its own. The worker implements the change, opens the pull request, and keeps it green through CI, review and rebases. It reports once the pull request is ready, or when it needs a decision.
- By default the lead starts an `orchestrator` in a folder beside the brief. It coordinates investigations and can finish with findings alone. When changes are in scope and needed, it plans one or more pull requests, writes the workstream's shared contract and a brief for each worker, starts a `pr-worker` per pull request, answers them from its brief, and merges their pull requests in order when the lead's merge rule lets it. It reports once the workstream is done, or when it needs a decision. When it may not merge, it also reports each pull request that is ready and can merge on its own, without waiting for the others. It runs on the lead's own model; the workers run on the model chosen for the sessions the lead starts.

Both report to the session that started them (`starter_hears: reports`), so the lead hears of a workstream only when it reports, stops without a report, or asks something its orchestrator could not answer, and after a daemon restart. Neither is offered to the `agent` tool. A running lead, orchestrator or worker moves to a new text of its agent when its session is [next compacted](/configuration/compaction#updated-instructions); one on Claude Code keeps the text it started with.

In a client that draws [surfaces](/tools-workspace#surfaces), such as Rho's terminal UI or Rho UI, the built-in lead keeps what needs you on one board, the surface `lead-board`: questions, approvals and merges, action items, and finished or failed work. Each item is one line with a title and, for a question, buttons for its answers, the recommended one highlighted. Open an item to read who asks, why, and what follows from each choice. Your answer, clicked or typed, goes to the lead, which passes it on and takes the item off. The board changes only when an item does, and its items also stand in the brief under `# Open items`. A lead without the `ui` tool, as one another session started, asks through `questionnaire` and lists what is open in its reply.

When a single blocked report wakes the built-in lead, it can use `sessions` `quiet_handoff` to send the reporting session a fix. If the session accepts the prompt, the turn can end without asking the model for a public reply. The tool call and result stay in the transcript and model context. Ordinary `prompt` never ends a turn this way. A decision, an unanswered question, a failed handoff or a final report still gets a reply. Asking the lead for status works as usual.

What it knows between turns is a file, `BRIEF.md` in its working directory, with only what is open or still binds: the goal, where it may work, what it may decide without you, standing rules, the workstreams, and what waits on you. Beside it, `LOG.md` records decisions and finished requests as they come, and `RULES.md` holds rules too long for the brief. It writes the brief from your first message when none exists, asking for the goal first when that message has none, and updates it in the turn something changes, without being asked. When the brief passes 12 KB, it copies it to `BRIEF-archive-<date>.md` and cuts it to about 6 KB. It reads the brief when it starts, renaming an older `brief.md` first, and again after its context is compacted, not every turn, since the conversation is still in its context until then. You can edit the brief at any time, but the lead does not see your edit until it rereads the file, so tell it when you change it. Start a lead in a directory of its own, since it spans repositories. The directories you add to its session (`--add-dir`, `/add-dir`, or a client's own control) are repositories it takes as chosen for it: it lists them in the brief with any you name, and asks before working in one you have not chosen.

It needs a running [daemon](/daemon) to start sessions, and a client that takes the daemon's turns to be told when one of them ends or asks a question; without that it only hears of them when you prompt it. It has a shell, to read git and GitHub state and to merge when the brief says it may. Its shell commands follow the [permission mode](/configuration/permissions) like any session's, so only its instructions keep it from changing code under Bypass. To change what it does, copy its prompt from `/agents` into `~/.rho/agents/lead.md` and edit that. An agent of your own with the id `lead` is offered to the `agent` tool like any other you define.

A lead, its orchestrators and its workers can also run on Claude Code, through your Claude subscription: see [Leads and workers](/subagents/claude-cli#leads-and-workers).

## Delegating work

Every `agent` call starts a background run and returns a six-character run ID immediately. There is no foreground mode or `background` parameter. Independent calls in the same batch run together.

### Per-call model selection

Select a different model without creating a custom agent definition:

```js
agent({
  agent_id: "reviewer",
  model: "openai-codex/gpt-6.1-sol",
  prompt: "Review the diff for correctness and security. Do not edit files."
})
agent({
  agent_id: "reviewer",
  model: "@independent-review",
  prompt: "Review the diff for maintainability. Do not edit files."
})
```

`model` is optional. Omit it to preserve the agent's existing model policy. An
explicit value replaces its model, provider, and auth pins for **this call only**,
including `prefer`, `require`, and `select` policies (all three currently pin the
same way). It does not change the definition, root defaults, prompt, tools, or
parent permission ceiling. The agent's reasoning and fast-mode policy still
apply (an [`[internal_agents.<id>]` entry](/integrations/plugins#plugin-agent-models)
turns fast mode off and its `reasoning`, when set, replaces the definition's); incompatible fast mode fails the launch rather than being silently disabled.

References use the same local catalog and [model aliases](/configuration#model-aliases)
as `/model`: `provider/model`, an unambiguous catalog model ID, or `@alias`.
Only the first slash separates provider and model: `myproxy/vendor/model` selects
`vendor/model` on `myproxy`. A bare alias target keeps the parent's provider.
Custom/discovered models must already be in the local model cache; refresh model
lists with `/refresh-models` if necessary. Delegation does not discover or invent models.

Compatible available parent auth is preferred; otherwise selection uses an
available login for the target model/provider. Definition auth pins do not carry
across an explicit override. Unknown/ambiguous models, undefined aliases, unavailable
cached models, missing credentials, and provider failures are explicit errors, never
fallback to the parent or pinned model. An available credential does not guarantee
the account has access; provider-side auth/access errors still fail the child.

Per-call overrides require `runtime: rho`. Claude CLI and Antigravity use
different model namespaces and reject this field; their existing definition-based
selection is unchanged. CLI, TUI, and ACP native delegation use the same binder.

Native `agent` receipts and `agents` structured status include the bound `provider`
and `model`; completion/status text and run artifacts also report that selection.

### Working in a worktree

Pass `worktree: true` to run the agent in a new git worktree of the workspace's repository, on a new branch, so its edits cannot collide with yours or other agents':

```js
agent({
  agent_id: "worker",
  worktree: true,
  prompt: "Implement the parser change and commit it."
})
```

The worktree is made the way a [session worktree](/daemon#sessions-in-worktrees) is: under the rho home's `worktrees` directory, starting from `origin`'s default branch or `HEAD` as `git.worktree_from_remote` says, with the agent at the same place in the repository as its parent. It does not include the parent's uncommitted changes, so ask the agent to commit what it does. The start receipt names the worktree, the branch, and what it started from; the completion and `agents status` name the worktree again, and `result.json` records it as `worktree`. Merge or cherry-pick from that branch yourself. Rho removes the worktree once it is clean, merged, and unused for a day, and keeps the branch. A workspace outside a git repository, or an agent that cannot bind (an unknown model, say), fails the call and starts no run; a worktree added for a launch that then fails, or for a cancelled call, is discarded. Each call adds its worktree when it is made, before the run waits for a slot under [`agent_concurrency`](/configuration#behavior). Every runtime honours it; under `rho acp --t3code` the host decides where its children work, so the argument is not offered.

Completions reach the parent automatically at safe provider boundaries. The parent can continue independent work or end its turn to wait for required results, without polling. Interactive sessions wake an idle parent. CLI and ACP runs wait for outstanding children before natural completion and deliver their results back into the same run, preserving its step limit and cancellation handling. They wait the same way for workflows and for background tasks started during the run; a background process started as a service neither holds the run nor wakes an idle parent. Side chats still disable delegation.

Cancellation, errors, and step limits end CLI and ACP runs without waiting for more child results. A CLI run then stops its remaining children; their saved status and artifacts remain available for inspection. An ACP session keeps them running, as the TUI does across cancelled turns, because hosts such as T3 Code cancel the open prompt to send each mid-turn message. The next prompt waits for the children and delivers their results. ACP sessions run in the [daemon](/daemon#subagents), so closing or reloading the session in the host does not stop its children either. Stop children with the `agents` tool. Under `rho acp --t3code`, children run as [T3 threads](/integrations/acp/t3-code#subagents-run-as-t3-threads) instead: they report to the parent through T3 and never hold a prompt open.

Rho-runtime agents stay in-process. `runtime: claude-cli` agents spawn the external `claude-agent-acp` adapter and still report through the same status and attachment files. The `agents` tool lists, inspects, cancels, or messages handles tracked by `SubagentManager`. Parent shutdown cancels active handles and waits for bounded cleanup. Delegated agents run without their own TUI. A delegated Rho agent sends its questions and tool approvals to the parent session, even after the turn that started it ends. The approval names the agent and its run. **Allow for session** applies only to that run, not to its parent, siblings or a later follow-up. A child cannot ask to leave Plan mode.

In Auto each run has its own classifier. It asks you when the session would, and denies instead if you are away. Where the session has nobody to ask, as in `rho run`, the classifier decides alone and other modes deny calls that need approval.

After `/new`, newly delegated runs belong to the new session, including their
completion notifications and artifacts. Existing runs keep their original parent
session; switching sessions does not transfer their notifications to the new one.

Parents can steer a running Rho-runtime child with `agents` action `message`, applied at the child's next provider turn. Claude children have neither `message_parent` nor `request_parent_action`.

ACP children (Claude Code, Antigravity, Devin and Kiro) take parent messages the same way. An agent on ACP v2 (Claude Code), or one on v1 that advertises steering (`_session/steering` in `initialize`), Antigravity, and Kiro, receives each message inside the turn that is running, and the attach view shows it as received. Otherwise, or when the agent declines because no turn is running, Rho sends the message as the child's next turn.

In Supervised and Auto, a delegated Claude Code agent asks for tool approvals in the session that started it. Without a parent that can ask you, it won’t start in Supervised. Allow edits, and Auto without such a parent, spawn only when `tools:` are bare names and `inherit_claude_config` is false. Claude auto-approves read-only Bash and `allowedTools` entries, so a specifier such as `Bash(git *)` (which exposes the Bash base tool) or inherited Claude settings would run actions outside the bound set and is refused. Those runs load no Claude settings (`settingSources: []`) so project hooks cannot widen the child, and Rho rejects every permission request. See [Claude permission modes](/subagents/claude-cli#permission-modes). Interactive permission-mode changes apply to delegated agents launched after the change. An already-running delegated agent keeps the launch-time mode because it cannot be retroactively sandboxed; future launches receive the changed mode.

Pass `--no-subagents` to remove delegation capabilities from a root invocation.

The child's attach view shows parent messages as incoming cards. For Rho children,
a card appears when the correction enters conversation history, not merely when
the parent queues it. ACP cards are labeled received when the agent accepts a
steer, and queued when the message waits for the next turn.
The cards are saved in the attachment journal and survive reattachment.

### Child-to-parent messages

Delegated agents work quietly by default. They should save findings for their final result, which is delivered automatically, rather than send acknowledgments, progress updates, or completion previews. This overrides general instructions to keep a human updated during substantial work.

Background Rho agents with an interactive parent have two non-blocking messaging tools:

| Tool | Use | Delivery |
| --- | --- | --- |
| `message_parent` | A useful, nonurgent finding that cannot wait for the final result | Queued for an otherwise-scheduled parent turn; never wakes an idle parent on its own |
| `request_parent_action` | A blocking decision or immediate coordination need, such as conflicting edits | Wakes an idle parent at a safe turn boundary; the message must state what action is needed |

Pending notices share a batch with action requests and completion notifications. Multiple notices already waiting at a boundary become one parent turn, not one turn per message. While the parent is working, notices wait for a safe provider boundary rather than interrupt streaming or tool work. Idle delivery still respects input and confirmation gates.

Delivered messages appear in left-rail transcript cards, distinct from human input.
Each card shows the task, sender, run ID, event type, and message body. Bodies use
the same Markdown formatting as assistant replies, including headings, emphasis,
and code blocks. Updates and results use the configured tool-output preview
length; clicking a card (or Ctrl+O on the latest one) expands the full
body and run details. Action requests and failed results show their full body
without expansion. Incoming cards remain visible in Zen mode. The event label
distinguishes an update from a completed, failed, or stopped run; receiving an
update does not imply that the child finished or paused.

Neither tool waits for a reply. Use `questionnaire` when a human must answer before the child can proceed; use `agents` action `message` to steer a child in response to an action request. Both child messaging tools and `agents` action `message` reject bodies over 8 KiB after trimming. Queued notices retain their end-to-end queue budget until delivery or discard. Ordinary notices are admitted while fewer than 32 notices are outstanding; action requests can use one additional reserved slot, so an ordinary backlog cannot prevent the request that wakes the parent to deliver it. Both tools fail explicitly when their allowance is full.

### Following up a finished agent

Once a Rho agent finished and its result reached the parent, `agents` action
`message` follows it up: the agent continues its own session, with everything
it already read and did, taking the message as its next turn. The follow-up
runs under the same run ID, title (a new one, if it had none), and workspace
(its worktree, if it had one), its turn appends to the run's attach view, and
its result is delivered like the first. Daemon job lists show it as another
run of the same agent session. The rail shows it again if it is still working
when the rail next refreshes; a follow-up that finishes sooner shows only as
its delivered result.

A follow-up runs in the permission mode its first run ran in or the
parent's mode now, whichever is narrower, so switching the parent to plan or
supervised also holds its follow-ups to it.

A follow-up is refused, with the reason, when:

- the agent ran on another runtime, such as Claude Code or Antigravity: the
  session its run shows under holds what the run showed, not a conversation
  Rho can continue;
- its session was not saved, as under `rho run --no-save`, or it ended before
  saving anything;
- the directory it worked in, such as a removed worktree, is gone;
- the result has not reached the parent yet: read it with `agents status`
  first, so the follow-up cannot replace a result nobody saw;
- a person has its session open in the daemon (below): follow up once the
  daemon [unloads](/daemon#unloading-idle-sessions) it, so two turns never
  write the session together.

You can follow up a finished Rho agent yourself, too: open its session with
`/resume <session>` in the TUI, then prompt it. The daemon reopens the
session as one of its own, which runs your turns with you answering its
approvals, in the permission mode a new session starts in rather than the
one the agent ran in, and can't start agents. It refuses while the agent's
run or a follow-up of it is still going. Deleting the parent session
deletes it too, unloading it first.

### Background delivery during a turn

The interactive parent collects child notices, agent completions, workflow results,
and process exits at safe provider boundaries after tool work, not only between
human messages. It also checks pending notifications before committing its final
response. Streaming stays live, so text may already be visible when a notification
arrives. Transcript notices wait until the current message's queued and buffered
text has finished, so they cannot split an assistant response. This display delay
does not delay delivery to the model. Completions, workflow/process results, and
action requests found at the final checkpoint cause another provider step.
Informational notices alone do not; they wait for an already-scheduled provider
request or join another delivery.
Completions arriving after the finalization handoff remain queued and wake an idle
parent as before.

Child messages retain their send order and run identity. When a terminal result is
in the same batch, earlier planning and progress are marked as historical context.
Rho does not guess which free-text findings are safe to delete. Reading a terminal
result through `agents status` or `agents stop` includes pending child notices as
earlier context and acknowledges their exact receipts, so they do not later wake
the parent as a fresh task. Polling a terminal process or workflow similarly
acknowledges its completion. A failed delivery attempt cannot undo a later explicit
acknowledgement.

### Parent-to-child messages in the transcript

Messages sent through `agents` action `message` show the task title first, then muted
`parent → <agent role> · queued` routing and an excerpt of the message itself. If a
run has no generated title yet, its first nonempty prompt line identifies the task.
This keeps different tasks using the same agent role distinguishable.

The excerpt uses your `max_tool_output_lines` setting. Press `Ctrl+O` or click
the card to see the complete message, full task title, and run ID.
Surrounding whitespace is trimmed to match the text accepted for delivery. The
durable receipt remains plain text for ACP clients and exported transcripts.
Short messages can also expand to show those details. Queued means the message was
accepted for delivery, not that the child has acted on it or completed its task.
Child-to-parent `message_parent` notices keep their existing notification display.

## Binding and security

Every invocation goes through the same binder. Rho-runtime agents resolve aliases and tool capabilities against the host. Claude-cli agents bind only for the `agent` tool and daemon sessions, and keep Claude's model/tool vocabulary. Delegated Rho agents cannot recurse through `agent`/`agents`, or start workflow runs, whose agent nodes would run outside the parent session's agent budget.

Details: [Binding and security](/subagents/binding-and-security).

## Claude Code as a runtime

Rho can hand a delegated agent to Claude Code, through the `claude-agent-acp` adapter, so a child run can use a Claude subscription while the parent stays in Rho. A [daemon session](/daemon#external-agent-sessions) can run on Claude Code too. This is not Anthropic API-key access, and the interactive and `rho run` roots cannot run on it.

Quick path: install `claude-agent-acp`, run `/login claude-code`, define an agent with `runtime: claude-cli`, then launch it through the `agent` tool under Plan or Bypass, or under Supervised or Auto from a session that can ask you. Allow edits, and Auto without a session that can ask you, work only for proven no-prompt `tools:` with `inherit_claude_config: false`; unknown Claude, plugin, and MCP names fail closed.

Full guide: [Claude Code as a runtime](/subagents/claude-cli).

## Google Antigravity as a runtime

Rho can hand a delegated agent to Google Antigravity (`agy acp`, agy 1.5.0 or later) so a child run can use Gemini models and agy's sign-in while the parent stays in Rho. A [daemon session](/daemon#external-agent-sessions) can run on Antigravity too. The interactive and `rho run` roots cannot run on it.

Quick path: install agy, run `/login antigravity`, define an agent with `runtime: antigravity` and a nonempty `tools:` list (agy enforces it through a per-run agy custom agent), then launch it through the `agent` tool under Plan or Bypass. Auto, Allow edits, and Supervised refuse at bind.

Full guide: [Google Antigravity as a runtime](/subagents/antigravity).

## Attachment and artifacts

Watch a delegated run with `/attach` or a click on its activity-rail row. The
picker lists runs from the current directory. Detaching does not cancel the run. Artifacts
live under the parent session folder when available, otherwise under
`~/.rho/subagents/<id>/`. The title model names each run so the activity rail
and attach picker can show role and title instead of a run id.

Details: [Attachment and artifacts](/subagents/attachment-and-artifacts).
