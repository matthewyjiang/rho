---
title: ACP host reference
---

Parent: [Agent Client Protocol](/integrations/acp).

What `rho acp` sends and accepts over ACP, for people building or debugging a host. For setup and everyday use, see [Agent Client Protocol](/integrations/acp). For T3 Code, see [T3 Code](/integrations/acp/t3-code).

`rho acp` is a client of the [rho daemon](/daemon): it maps each ACP session to a daemon session and relays it. The daemon runs the turns, tools, and logins, so where this page says Rho does something in a session, the daemon does it, as the [protocol reference](/protocol) describes. A daemon that cannot be reached or started fails the request with `internal_error` naming the cause.

## Initialize

Rho speaks ACP protocol versions 1 and 2 (Preview) and answers each connection with the highest version at or below the one the host asked for; a request for version 0 fails with `-32022` (see [Protocol v2](#protocol-v2), Errors and validation). The same negotiation applies to `rho acp --t3code`; use an up-to-date T3 Code build as described in [T3 Code](/integrations/acp/t3-code). The rest of this page describes v1. See [Protocol v2](#protocol-v2) for what changes on a v2 connection. The response carries `agentInfo` (v2: `info`) with `name: "rho"`, `title: "Rho"`, and `version` set to what `rho --version` prints.

Every connection must start with `initialize`; Rho picks the protocol version from it and closes a connection that sends anything else first.

stdout is protocol only and logs go to stderr. Do not write other text to stdout, and do not point a logger at stdout while a host is connected.

Rho advertises:

| Capability | Meaning |
| --- | --- |
| `loadSession` | `session/load`. See [Load and replay](#load-and-replay). |
| `promptCapabilities.image`, `.embeddedContext` | Prompts may carry images and embedded resources. `audio` is `false`. |
| `sessionCapabilities.list`, `.delete` | Saved sessions as host history. See [List and delete](#list-and-delete). |
| `sessionCapabilities.resume` | `session/resume`. See [Resume](#resume). |
| `sessionCapabilities.close` | Close a live session. See [Close](#close). |
| `sessionCapabilities.additionalDirectories` | Extra workspace roots. See [Workspace roots](#workspace-roots). |
| `mcpCapabilities.http` | Host MCP servers over Streamable HTTP. `sse` is not advertised. See [MCP servers](#mcp-servers). |
| `auth.logout` | `logout`. See [Logout](#logout). |

Rho reads these host capabilities. It never sends `fs/*` or `terminal/*` requests, whatever the host advertises: tools run in the daemon, on the files on disk and in its own processes.

| Host capability | Effect |
| --- | --- |
| `clientCapabilities.auth.terminal` | Terminal sign-in methods. See [Authentication](#authentication). |
| `clientCapabilities.session.compaction` | `compaction_update` cards. |
| `clientCapabilities.session.notices` | Non-conversation information as `notice`. |
| `clientCapabilities.session.configOptions.boolean` | `fast_mode` as a boolean switch. See [Fast mode](#fast-mode). |
| `clientCapabilities.elicitation.form` | The `questionnaire` tool and MCP elicitation. See [Questions](#questions). |
| `clientCapabilities.elicitation.url` | OAuth sign-in through `authenticate`. See [Authentication](#authentication). |
| `clientInfo.name` `t3-code` | T3 Code's [question form shape](#t3-code-forms). |

## Protocol v2

A host that sends `"protocolVersion": 2` gets the [ACP v2 Preview](https://agentclientprotocol.com/protocol/v2/migration), as version 5.6.1 of the `agent-client-protocol` crate defines it. The Preview can still change before ACP v2 is final, and Rho follows it. What Rho leaves out is in [Left out on v2](#left-out-on-v2), and how it fares in the ACP test kit is in [Conformance](#conformance). Rho's behavior is the same as on v1 except where v2 changed the protocol:

- **Initialize.** `capabilities.session` advertises the baseline session methods with `prompt.image`, `prompt.embeddedContext`, `mcp.stdio`, `mcp.http`, `delete`, `additionalDirectories`, and `systemPrompt` with `mode.override`. Auth methods carry `methodId`. Compaction cards, notices, and boolean config options need no host capability.
- **Prompt lifecycle.** Once the session inserts the prompt's message, Rho sends a `user_message`, then `state_update` `running`, and answers `session/prompt` with the message's `messageId`. A prompt whose message is saved, a model turn or a `/workflow:` start, is accepted once the message is saved, so a later replay gives it the same `messageId`; a command that saves nothing, such as `/compact`, gets an ID that is not replayed. The turn ends with `state_update` `idle` carrying the stop reason, or `stopReason: "error"` with the error when the turn failed after it started. A prompt sent while a turn runs, the host's own, another client's, or one Rho starts itself, is never refused: Rho holds it, leaving `session/prompt` unanswered, and inserts held prompts one at a time in the order they arrived, each as a new turn once the session is `idle`. An error answer to `session/prompt` means the message was never inserted, as when the session is unknown or closing, the command is rejected, or a cancel arrives first; no updates are sent for it. `session/cancel` ends the turn with `idle` and `cancelled`, withdraws its open permission requests and questions with `$/cancel_request`, and answers every prompt still held when it arrives with `request_cancelled` (`-32800`); `$/cancel_request` for a held prompt does the same for that prompt. A held prompt is never inserted after either. Prompts held in `rho acp` are lost if its process exits. While the turn waits for the host to answer a permission request, the state is `requires_action`, then `running` again once it is answered.
- **Retried prompts.** A `session/prompt` that carries an `idempotencyKey` an earlier prompt in the session carried inserts nothing: Rho answers it with the first prompt's `messageId` and sends no `user_message` and no state for it. A retry of a prompt Rho still holds is answered when that prompt is, with the same outcome, and `$/cancel_request` for either withdraws the held prompt. Rho knows a key for as long as the session keeps the prompt's saved message, on any branch of the conversation, also after `rho acp` or the daemon restarts, and the key of a command that saves nothing, such as `/compact`, while the daemon keeps the session loaded or until another turn starts. The daemon compares only keys, never the prompt, and saves only a one-way digest of each key. An empty key or one longer than 255 characters fails with `-32602`. A retry of a prompt another connection inserted is answered at once, even while a turn runs. `rho acp` sends keys only to a daemon that says it recognizes retries; an older daemon gets none, so a retry through it inserts the prompt again.
- **Resume.** `session/load` is gone. `session/resume` with `replayFrom: {"type": "start"}` replays the conversation as [Load and replay](#load-and-replay) describes, sending each message with empty content (`user_message`, `agent_message`, or `agent_thought`) before its chunks, so a host that still holds the message replaces it instead of appending; without `replayFrom` it replays nothing. The replay holds the conversation only: no states, notices, titles, or usage. Each replayed update carries `isReplay: true` in the notification's `params._meta`, never in the entity's `_meta`, which v2 keeps. The replay ends with one `replay_complete`, also when there is nothing to replay. A turn still under way is split there: its updates so far are history, and the rest, along with any permission request or question it waits on, follows the `session/resume` answer. Before answering, both forms send the session's `state_update` (`idle`, `running` while a turn another client started is under way, or `requires_action` while that turn waits for an answer), then a `session_info_update`, which carries the title once the session has one and is empty before that, and the last `usage_update`, if any. Rho then sends `idle` when that turn ends, with its stop reason when Rho saw how it ended, unless the host prompts first, since that prompt's own updates report the session from then on. Resuming a session already open on the same connection keeps its prompt running: Rho attaches again in place and sends the same replay, `replay_complete` and current state, and the prompt's turn goes on streaming after the answer. A permission request or question already put to the host stays open and is not sent again. Other replay cursors fail with invalid params.
- **Lost daemon.** When `rho acp` loses its daemon connection, as when the daemon stops or restarts, each open session reports `state_update` `unknown` with no `background` list. A turn under way is not reported as ended. The next request about the session attaches again and first sends its current `state_update`, except that a prompt sends no `idle` first, since its own `running` follows; Rho then sends `idle` when a turn it finds running ends.
- **Close and delete.** `session/close` stops the session's work before it answers: it answers every held prompt with `request_cancelled` (`-32800`), ends the turn under way, whoever started it, with `idle` and `cancelled`, withdraws the session's open permission requests and questions with `$/cancel_request`, and stops each piece of background work the last `background` list named. The model gets the stopped work's results at the session's next prompt, unless the daemon unloads the idle session first, which drops them; Rho starts no turn of its own for them. After the answer Rho sends nothing for the session. A `terminal_update` with `exitStatus` comes before the answer only when the process ended by then; a host should treat a listed terminal without one as exited. T3 Code defers closing a thread while its background work runs, for up to 4 hours, so work still running after that dies when T3 Code releases the session. `session/delete` does the same, then deletes the session, together with whatever of its background work is still running. A session another connection or client is running a turn in is deleted too: Rho cancels that turn, which that connection sees end `cancelled`, and deletes once it ended. The connection's end only detaches its sessions, and their work runs on. On v1, closing detaches without stopping anything.
- **System prompt.** `session/new` and `session/resume` take a `systemPrompt` of text blocks, joined as paragraphs. `append` adds the text after Rho's whole system prompt, under `# Host instructions`. `override` replaces Rho's default instructions: its base prompt, a [per-model prompt file](/configuration/model-prompts), and its tool-usage guidance. Rho keeps what describes the session's workspace and environment: the working directory, the running model and the advisor's, MCP and OpenAPI context, `AGENTS.md` files, the skill listing, and the instructions an agent definition adds. Neither mode changes the session's tools, MCP servers, permissions, or config options. The session saves the prompt, so a `session/resume` that omits `systemPrompt` keeps it, even after a daemon restart. A `session/resume` with a different one replaces it from the session's next turn; a turn under way keeps the prompt it started with. A session that leaves Rho's prompt out (`--no-system-prompt`) gives the model the host's text alone in either mode. With an agent whose own prompt replaces Rho's, `append` adds the text after that prompt and `override` replaces it. v1 hosts can't send a system prompt.
- **Setup responses.** `session/new` and `session/resume` answer with `configOptions` (`configId`, `groupId`) and `availableCommands` instead of sending the command list afterwards. There is no `modes` field and no `session/set_mode`; use the `mode` config option.
- **Updates.** Tool calls are created by their first `tool_call_update`. A call still running when a cancel ends the turn ends `cancelled`; one still running when the turn ends any other way ends `failed`, as does every interrupted call in a replay, which doesn't record the cancel. The checklist is a `plan_update` with `planId` `rho-todos`, and clearing it sends `plan_removed`. Entries are `pending`, `in_progress`, or `completed`: Rho's todo list has no cancelled state, so an entry is never `cancelled`. Commands are tagged `type: "command"` and their input hints `type: "text"`. A location's `line` counts from 1, as v2 requires, so line 1 of a file is `1`; see [Tool kinds and locations](#tool-kinds-and-locations) for v1. `current_mode_update` is not sent; mode changes arrive as `config_option_update`.
- **Diffs.** Each file change is a `changes` entry (`add`, `delete`, `modify`, or `move` with `oldPath`) with a `git_patch` using absolute paths, including in a move's `rename from` and `rename to` lines. A move that also edits the file is one `move` entry whose patch carries the edit. A path Git would quote gets no patch.
- **Permissions.** The approval's question is the request `title`: its reason, after the command it runs or the session it acts on and before the text it sends there, or `Allow this tool call?` when there is none, as `supervised` mode and another runtime's agent do; the tool call goes in `subject`. A plan approval's subject is the `exit_plan_mode` tool call, and the plan is also sent before the request as a markdown `plan_update` with `planId` `rho-plan`; `plan_removed` removes it once it is no longer proposed: the host kept planning or answered anything else that approves nothing, or the request ended without this host's approval, as when another client answers it or a cancel withdraws it. A `cancelled` outcome, or an outcome Rho doesn't know, rejects the request, as "Reject once" or "Keep planning" would, and the turn goes on. After `session/cancel`, Rho doesn't forward the host's answers to that turn's open requests, since the cancel withdraws them; the asking call ends `cancelled`.
- **Elicitation.** Forms leave out a string property's `pattern`, which v2 removed. A question's form is scoped by `sessionId` and the asking tool call's `toolCallId`, and a sign-in's by `requestId` alone. An `action` Rho doesn't know counts as `cancel`.
- **Authentication.** `authenticate` and `logout` are `auth/login` and `auth/logout`.
- **Errors and validation.** A request naming a session that doesn't exist or isn't open on the connection (`session/prompt`, `session/resume`, `session/set_config_option`, `tool_call/cancel`, `terminal/cancel`) fails with `-32002` and `data.sessionId` set to the requested ID. `-32602` (invalid params) refuses each of these, and none of them creates a session or inserts a prompt:
  - a prompt with no content blocks, or with a block type Rho doesn't advertise, such as `audio`;
  - a `systemPrompt` in a mode other than `append` or `override`, with a block other than `text`, with no blocks, or whose text is empty or only whitespace, or any `systemPrompt` while the running daemon is too old to apply one (`rho daemon restart` replaces it);
  - two MCP servers with the same `name`;
  - a stdio MCP server whose `command` isn't an absolute path.

  Two version rules apply on every connection, v1 ones included:
  - `protocolVersion: 0` fails with `-32022` and `data` `{"requested": 0, "supported": [1, 2]}`; it no longer falls back to v1.
  - A missing or malformed `protocolVersion` fails with `-32602` and leaves the connection uninitialized, so the host can send a corrected `initialize`.

  On v2, a host may repeat `initialize` before its first other request, and the latest one that succeeded decides what Rho uses. A v1 connection keeps its first `initialize`.

  When the host closes the connection without reading the last reply, `rho acp` exits with status 0.

### Background work on v2

On v2 a prompt does not wait for the background work it starts: the turn ends with `idle`, and when the work finishes, Rho starts a turn of its own to give the model the result, reported as `running`, then `idle`. Under `--t3code`, T3 Code starts that turn instead, as [Wake on background results](/integrations/acp/t3-code#wake-on-background-results) describes. A turn another client starts in the session is reported the same way. Work starts only from a turn's tool calls, so a session is never `idle` when a piece of work is announced. A prompt sent while such a turn runs is held until the turn ends, as in [Protocol v2](#protocol-v2). Every `state_update` carries `background`, the work still running:

- A background process is a terminal whose `terminalId` is the process ID. Rho announces it with a `terminal_update` carrying its `command` and its absolute `cwd`, the session's directory, before the first state that lists it. The `process` tool call that started it has a `terminal` content item naming it, live and in a replay, while the process runs. While the terminal is listed, Rho reads the process's output from the daemon every 250 ms and sends what is new as a `terminal_output_chunk`; stdout and stderr share the terminal, in the order Rho reads them. A `session/resume` sends the output the daemon still retains as the announcement's `output` snapshot, which replaces what the host kept, and new chunks follow it. Once the process ends, Rho sends the rest of its output, then a `terminal_update` with its `exitStatus` (with the `exitCode`, when it exited with one), then the state that drops it. Output is the bytes the process wrote when they are UTF-8, including a character split across two writes; other bytes arrive as U+FFFD.
- A workflow run is a tool call `rho-workflow-<run id>`, announced with a `tool_call_update` titled with the workflow's name, `in_progress`, then `completed`, `failed`, or `cancelled` once the run ends.
- A delegated agent is a child session whose `sessionId` is the agent's Rho session, or the session a run on Claude Code or Antigravity shows its events under (its run ID before rho 3.10), announced with a `subagent_update` on its parent, `running`, with its task as the title. The `agent` tool call that started it has a `session` content item naming it. See [Child sessions](#child-sessions).

Each announcement carries `capabilities.cancel` while the work runs, so every running terminal and workflow run can be cancelled; its final update, which reports the exit status or final status, sets `capabilities` to `null`. `terminal/cancel` terminates a process and `tool_call/cancel` cancels a workflow run, and `session/cancel` with a delegated agent's `sessionId` cancels that agent. Each answers once the stop is requested; the final update follows when the work ends. Cancelling work that is not running fails with invalid params. A `session/resume` announces the running work again before its `state_update`. Work outlives the connection, but not a close: `session/close` and `session/delete` stop it, as [Protocol v2](#protocol-v2) describes. Under `--t3code` that rarely matters, because T3 Code defers closing a thread while its background work runs. Work still running after 4 hours dies when T3 Code releases the session.

### Child sessions

A delegated agent on Rho's runtime writes its own session, which Rho follows from the daemon and relays as the child's own updates, under the child's `sessionId`. Rho first sends the child's `cwd` and `additionalDirectories` on the parent's `subagent_update`, then the child's options as a `config_option_update` on the child, each `select` offering only its current value, since a host may not change them; the model is among them. The task the parent gave it is a `session_message` from the parent, never a user message. Its messages, thoughts, and tool calls follow as any session's. Its state is its own `state_update`, `running` or `requires_action`, then `idle` with the stop reason `end_turn`, `cancelled`, or `error`, and each one is mirrored as the `state` of the parent's `subagent_update`. Rho follows a child from the `agent` call's link as well as from the parent's background list, so a child that starts and ends between two of its parent's reports, which no `background` list shows, gets its updates and state too. A child that ends before Rho can follow it ends `idle` with how its run ended; one Rho can no longer follow, as when the daemon connection is lost, is `unknown`. A question the agent asks is an `elicitation/create` scoped to the child's `sessionId`, and is answered on the parent as before. The agent's own approvals never reach the host: delegated agents run unattended.

A session the agent starts with the `sessions` tool (`action: "new"`) is a child too, announced with a `subagent_update` on its parent before anything carries its `sessionId`, and the `sessions` call that started it has a `session` content item naming it. Rho follows it the same way: its directories, options, task as a `session_message` from the parent, messages, tool calls, and states, each state mirrored on the parent. It isn't background work, so no `background` list names it and it has no `capabilities.cancel`. It outlives its turns: the parent may prompt it again, and its states follow on the same child. Its title is its own session's, sent as the `title` of the parent's `subagent_update` once Rho titles or renames it. It waits for a person, as any session started this way does, so Rho asks the host its approvals, plan approvals, and questions as it asks the parent's, but with the child's `sessionId` on each `session/request_permission` and `elicitation/create`; the child is `requires_action` meanwhile. The first answer from any Rho client wins, and the others' requests are withdrawn with `$/cancel_request`. Unlike the parent's, the child's questions keep their timeout while the host asks them, so a question with fallback answers that no one answers is withdrawn as it times out, and the child carries on. A host without forms leaves the child's questions to another client. After a `session/resume` of the parent, the child's open requests are asked again once the host has the response. A `sessions` call that prompts or otherwise names a session the call didn't start links nothing, since v2 links only a session the host knows; if that session is a child Rho stopped following, Rho follows it again. When the daemon had unloaded it, Rho picks up where the host left it: the task the call gave it, then its updates and states from `running` on, even for a turn that ended before Rho looked; otherwise it reports the child's state from then on. A session that a delegated agent or workflow run starts belongs to the session whose turn runs it: Rho announces it when that session resumes, not while it runs. ACP v1 hosts hear only the call's result.

A host may send `session/cancel` for a child while its `capabilities.cancel` is set, which cancels that agent and not the parent. `session/prompt`, `session/resume`, `session/close`, `session/delete`, and `session/set_config_option` naming a child fail with `-32602`. `session/list` lists no delegated agents, and leaves out a session another session started while that session is on the same page; one whose parent isn't, as when the parent was deleted, is listed, since nothing else would show it. The child's own background work is not shown. A parent's `session/cancel` does not reach its children. Delegated agents are background work, which only `session/close`, `session/delete`, or a cancel of the child stops. A session the parent started is not: nothing sent for the parent stops it, and it runs on as a session of its own. After a close the host can no longer name the parent's children.

A `session/resume` of the parent announces its children again. With `replayFrom`, the replayed `agent` calls announce theirs before linking them, each running child's history so far follows under its own `sessionId` with its own `replay_complete`, then its current options and state, and every other child announced in the replay gets its own `replay_complete` too, all before the answer. Without `replayFrom`, a running child's updates from then on follow its announcement. Rho doesn't replay the history of a delegated agent that ended. Every session the parent started is announced again, with its title, before the answer, as the daemon's job list records it, then relayed as a running child is; one whose session is idle reports `idle` with how its last turn ended, and one Rho can't observe, as when it was deleted, is `unknown`.

Under `--t3code`, background processes and workflow runs are listed as above, but delegated agents are not: the `agent` tool hands each one to T3 Code as a task that runs in a T3 thread, which T3 Code shows and cancels itself. Rho keeps only the task's ID, and it is not told when the task ends.

### Left out on v2

These parts of the Preview are optional, and Rho does not implement them:

- **Methods.** `session/fork`, `session/archive` and `session/unarchive`, `session/set_title`, `session/options`, and `auth/status` are not advertised. Titles come from Rho, as on v1 ([Titles](#titles)).
- **Prompt blocks.** `audio` blocks fail with `-32602`, and `skill` blocks are not advertised. Skills are `$<name>` commands, as on v1 ([Skills](#skills)).
- **Cancelling one call.** A foreground tool call carries no `capabilities.cancel`: Rho can't stop one tool without ending its turn, so `session/cancel` stops the turn and its calls. Only background terminals, workflow runs, and child sessions can be cancelled one at a time.
- **Streamed content.** Tool output, a compaction's summary, and a child's task arrive whole, in `tool_call_update`, `compaction_update`, and `session_message`, never as `tool_call_content_chunk`, `compaction_summary_chunk`, or `session_message_chunk`. A `session_message` names the sender and recipient sessions but no message IDs.
- **States Rho has none of.** No tool call is `paused`, since Rho has no suspended work, and no checklist entry is `cancelled`, since Rho's todo list has no such state.
- **Other updates.** Rho sends no `cursor_update` or `prompt_suggestions_update`, puts no trace context (`traceparent`, `tracestate`, `baggage`) in `_meta`, and gives a proposed plan no `path`.
- **Permission subjects.** Every approval names the tool call that asks, so no request has a `command` subject or none.
- **Children's requests.** A delegated agent never asks the host for approval, since delegated agents run unattended; a session the agent started does, under its own `sessionId`. A child's own background work is not shown ([Child sessions](#child-sessions)).

### Conformance

Rho is checked against the [ACP test kit](https://github.com/agentclientprotocol/acp-tck) (TCK) v0.5.0 for protocol version 2. Its `full` run, with fixture tool calls as prompts, has 180 requirements passing, none failing, and 116 skipped, and the kit rates Rho conformant. Every skip is expected:

| Why it skips | Requirements |
| --- | --- |
| Rho leaves the feature out ([Left out on v2](#left-out-on-v2)) | `ARCHIVE-002`–`006`, `201`; `FORK-201`–`206`; `CURSOR-001`–`004`; `OPTIONS-001`–`011`, `201`; `LIST-208`, `209` (set title); `AUTH-007`, `008` (`auth/status`); `PROMPTCAP-002` (audio); `PROMPTCAP-202`, `COMMANDS-202` (skill blocks); `SUGGEST-001`–`004`; `META-203` (trace context); `PLAN-003`; `SUBAGENT-009`, `013` |
| The kit's client can run no sign-in method, so Rho offers none ([Authentication](#authentication)) | `AUTH-001`, `003`, `004`, `206`, `208`, `210`, `211` |
| Rho never produces the case the requirement judges | `SUBAGENT-202`: delegated agents are background work, which a parent's `session/cancel` doesn't reach, and the parent's turn has ended before the kit cancels it. `SUBAGENT-203`, `204`: delegated agents never ask for approval, and the kit's runs start no session with the `sessions` tool. `TERMCANCEL-204`, `205`: a terminal's `cancel` is withdrawn as it exits. `TERMCANCEL-208`, `209`: every running terminal can be cancelled. `TOOLCANCEL-201`–`211`: the only tool call that can be cancelled on its own is a workflow run, and the kit's runs start none. `TERMCANCEL-203`: a child's background work is not shown. `STATE-210`: work never starts while the session is `idle`. `RESUME-222`: Rho sends no request before `replay_complete`, as a waiting one follows the answer. `DELETE-003`: a session closed before its first prompt saved nothing, so `session/list` never lists it. `ADDDIRS-204`: applies only to agents without `additionalDirectories`. `META-204`: the exchange it judges carries no `_meta`. |
| Not exercised by the `full` run, which approves every call and runs one tool per turn. Runs of the kit whose prompts ask for approval, start background work, or edit files exercise most of them, and Rho's own tests cover these behaviors too | Permission requests: `CANCEL-209`, `213`, `CLOSE-205`, `ENUM-203`, `JSONRPC-202`, `PATCH-209`, `PERM-002`, `201`–`204`, `STATE-205`. Tool calls, diffs, terminals and background work in the turn: `INFO-BACKGROUND-202`, `PATCH-204`–`208`, `210`–`216`, `RESUME-213`, `STATE-207`–`209`, `TERMCANCEL-201`, `202`, `206`, `207`, `210`, `211`. A child that answers within the kit's quiet period, where the run's children work for 5 seconds first: `SUBAGENT-011`, `012`, `205`–`207` |
| The kit records the requirement without judging it | `CANCEL-204`, `PROMPT-207` |

## Authentication

Rho advertises one authentication method per auth profile the daemon lists. Where it runs depends on the host:

| Auth profile | Host advertises `elicitation.url` | Otherwise |
| --- | --- | --- |
| OAuth (Codex, GitHub Copilot, SpaceXSI, Kimi, Meta, OpenRouter) | Agent method, run by `authenticate` | Terminal method, if the host advertises `auth.terminal` |
| API key | Terminal method, if the host advertises `auth.terminal` | Same |

API keys never travel over ACP, since hosts log their messages, so they are entered only in a terminal. A host that can run neither kind gets no methods, and so does every host when the daemon cannot be reached.

### Agent methods

An agent method has no `type`, which is ACP's default, and its ID is the auth profile. `authenticate` starts the profile's login in the daemon, as `rho login <auth-profile>` does: a browser callback where a browser can appear, and device code over SSH or headless. Rho does not open a browser itself. It sends one URL-mode `elicitation/create` scoped to the `authenticate` request (`requestId`). The URL is the authorize URL or, for device code, the verification URL with the code filled in when the provider supplies one. The message names the provider and includes any device code.

When the provider confirms the login, the daemon saves the credentials, Rho sends `elicitation/complete` for that elicitation, and answers `authenticate` with an empty result. A declined or dismissed elicitation, or `$/cancel_request` for `authenticate`, cancels the login in the daemon, and the request fails with `request_cancelled` (`-32800`). A failed login answers `internal_error` with a reason that does not include the credential. If the host rejects the elicitation, the reason names the `rho login <auth-profile>` command to run instead. A host that does not advertise `elicitation.url` gets `invalid_params` naming that command.

One login runs at a time per connection: a new `authenticate` cancels one still waiting, which then fails with `request_cancelled`, so a host that leaves sign-in without `$/cancel_request` does not keep a login running. The daemon runs one login per auth profile, so a login another client already started fails with `invalid_request`, as does a profile whose credential is set in the daemon's environment, such as `OPENAI_API_KEY`.

### Terminal methods

Each terminal method appends `--login <auth-profile>` to the configured agent invocation; for example, T3 Code launches `rho acp --t3code --login codex` in its sign-in terminal. This signs in through the daemon, as `rho login` does, instead of serving ACP, and needs no working model. API-key input is hidden, including pasted keys. Browser and device-code methods use the same flows as `rho login <provider>`. Cancelled and failed terminal logins exit nonzero, so a zero exit means the provider confirmed the login or the key was saved.

Rho advertises no method for a sign-in whose approval the provider never reports, such as Ollama Cloud's device key, and `rho acp --login` refuses one: sign in with `rho login <auth-profile>` instead.

Credentials stay in the daemon's [credential store](/daemon#credentials), not in ACP messages.

### Credential failures

When a prompt's turn fails because the selected provider has no credentials, the credential store cannot read them, or the provider refuses them, `session/prompt` fails with ACP `auth_required` (`-32000`) instead of an internal error. A refusal covers a revoked API key and an OAuth session whose refresh token expired or was revoked, and applies to model turns and `/compact` alike. The message comes from the daemon and names only the provider, the auth profile, and how to log in; it never contains the credential or the provider's raw response. A turn that fails on its configuration fails with `invalid_params`.

After a successful login, no reconnect is needed, however it signed in. The daemon applies a sign-in to every session it runs from that session's next prompt.

### Logout

`logout` deletes the saved credentials of the auth profile the workspace config selects, as `/logout <provider>` does in the TUI, through the daemon. With no auth profile selected, it fails with `invalid_request` (`-32600`) and deletes nothing. Credentials for other auth profiles are kept. The credentials are deleted from the daemon's store, so every session the daemon runs, whichever client opened it, and other Rho processes that share the store must sign in again; the daemon's sessions fail with `auth_required` from their next prompt. A profile whose credential is set in the daemon's environment cannot be signed out from ACP: `logout` fails with `invalid_request` naming the variable. A store that cannot be opened or written fails with `internal_error`. The result is empty.

`logout` and agent-method `authenticate` run one at a time. A `logout` cancels an `authenticate` still waiting, which fails with `request_cancelled` (`-32800`), so that login cannot save after the logout. A later `authenticate` likewise cancels a `logout` still waiting. A terminal login runs in its own process and is not affected.

## Sessions

ACP sessions are daemon sessions: they run in the daemon, persist under `~/.rho/sessions`, and appear in `rho sessions list` and `rho -R`. See [Sessions](/sessions). `session/new` opens one in the daemon; `session/load` and `session/resume` attach to a saved or running one, reopening it in the daemon when it is not loaded there.

Any number of clients can attach the same session: another `rho acp` process, [`rho attach`](/automation-cli#attaching-to-a-daemon-session), or another [daemon client](/protocol). A prompt another client sends shows up in the host as a user message followed by its turn. A `session/prompt` while another client's turn runs fails with `invalid_request`.

### List and delete

Listing and deleting saved history do not start a model or require provider credentials.

- `session/list` returns the daemon's [session list](/protocol#listing-renaming-and-deleting-sessions) newest first: those of `cwd` when the request names one, else those of every workspace. It lists the same sessions `/resume` offers, so sessions with nothing saved yet are left out, and so are sessions whose workspace directory no longer exists, unless it was a worktree the daemon [removed](/daemon#sessions-in-worktrees), which loading the session adds back. Each entry has the session's `cwd`, its saved [workspace roots](#workspace-roots) as `additionalDirectories` (leaving out roots that no longer exist), its title (or, when untitled, its first message on one line), and `updatedAt`. Pages hold 100 sessions; pass `nextCursor` back as `cursor` for the next page. Every listed `sessionId` opens with `session/load`, except one whose removed worktree can't be added back, as when its repository is gone: that load fails and says why.
- `session/delete` deletes a saved session through the daemon, the same way `rho sessions rm` does, including its delegated-agent runs. A session open on this connection is detached first, after its prompt is cancelled and its turn has ended, since hosts such as Zed may delete a thread from history without closing it. Deleting is idempotent: an ID with nothing saved, whether never created or already deleted, succeeds. The daemon refuses a session another Rho process, such as a TUI, has open (`invalid_request`, `-32600`), and one with a turn or background work still running.

### Load and replay

`session/load` replays the session as message chunks and tool calls/updates marked with `_meta.isReplay: true`. Hosts that keep their own transcript can skip these notifications; hosts that rebuild the transcript from the replay can ignore the marker.

- The replay is the saved conversation, then the turn under way, if any, whose later events arrive live.
- Tool cards retain their saved names, arguments, success/failure status, output, and tool-owned images. Background result cards replay too, and so does each compaction, as a `completed` `compaction_update` card on hosts that advertise compaction and a notice on others.
- Each saved message replays as one chunk carrying a `messageId` (see [Message IDs](#message-ids)). IDs are derived from where the message was saved, so loading the same session again replays the same IDs.
- Each replayed call gets an ACP identity of its own, so provider IDs reused across turns do not collapse distinct cards.
- A call without a saved result, such as an interrupted one, is marked failed rather than left running.
- A finished call may arrive as one `tool_call`, already `completed` or `failed`, with its output. Others, such as a cancelled call, arrive `in_progress`, then update.
- The checklist, if any, closes the replay as a `plan`. When the history holds no title update, the session's stored title follows as `session_info_update`.

Nothing beyond the replay is sent while `session/load` is in flight, because hosts such as T3 Code discard live updates for a session until its load completes. After the response, Rho sends the command list, then puts any approvals and questions still open in the session to the host.

A session open in another Rho process that is not a daemon client, such as a terminal TUI or a foreground `rho run`, fails to load with `invalid_request` (`-32600`) naming the session, because only one process writes a session file at a time. Loading a session already open on this connection detaches it and attaches it again.

The session keeps the mode, model, reasoning, and fast mode a client last chose for it, across reloads and daemon restarts; one no client changed takes the configured settings again when the daemon reopens it. `/agent:` sessions rebind to their agent's prompt, tools, and model, and [per-call model](#per-call-model) children restore their saved selection.

### Resume

`session/resume` opens a session the way `session/load` does, for hosts that keep their own transcript. It takes the same `cwd`, `additionalDirectories`, and `mcpServers`, follows the same rules, answers with the same modes and config options, and sends the command list after its response. It replays nothing: no `session/update` reaches the host before the response. A session from `session/new` that was never prompted has no file yet; the daemon keeps it loaded, so it resumes until the daemon stops.

### Close

Hosts such as Zed and T3 Code send `session/close` when a thread closes. Rho cancels the prompt this host is running in the session, as `session/cancel` would, then detaches. The session stays in the daemon, with its MCP servers, background processes, and delegated agents, until the daemon [unloads it](/daemon#unloading-idle-sessions); `session/load` can open it again, unless it closed before its first prompt saved it, which the daemon then discards. Closing an ID with no session open on this connection succeeds and does nothing.

When the host closes its stdio, or the `rho acp` process gets `SIGINT`, `SIGTERM`, or `SIGHUP`, every session it has open is closed the same way; a second signal exits without waiting for the daemon. A process killed with `SIGKILL`, or one that crashes, closes nothing: a prompt it was running keeps its turn running in the daemon, where another client can cancel it.

## Session updates

During a session, Rho sends:

| Update | When and what |
| --- | --- |
| `tool_call`, `tool_call_update` | A call starts, then progress and a final `completed` or `failed`. A call to a tool that does not exist arrives as a single `failed` `tool_call`. Calls still running when a prompt ends, such as after `session/cancel`, get a final `failed` before the prompt response, since ACP v1 has no cancelled tool status; a call a cancel interrupted carries `_meta: {"rho/toolCancelled": true}`. |
| `usage_update` | Context fill (`used`) and the model's window (`size`, `0` when unknown), at each model step and compaction and when a prompt ends. Also the cumulative `cost`; see [Cost](#cost). |
| `plan` | The full `todo` checklist whenever it differs from the last one the host received. An empty `entries` list means the checklist was cleared, per ACP v1. |
| `config_option_update` | The complete option list when it changes, including after `/agent:<name>` selects a different model or tool set and after either settings API applies a change. Hosts replace their previous options, so controls that no longer apply disappear. |
| `available_commands_update` | The complete command list when it changes. See [Commands](#commands). |
| `current_mode_update` | After plan approval switches the mode. |
| `compaction_update` | Each compaction, automatic or `/compact`, when the host advertises `clientCapabilities.session.compaction`. See [Compaction](#compaction). |
| `session_info_update` | The session's `title` once Rho names it. See [Titles](#titles). |
| `notice` | Information outside the conversation that the daemon reports, when the host advertises `clientCapabilities.session.notices`; other hosts get it as an agent message. |

### Message IDs

Every `agent_message_chunk` and `agent_thought_chunk` carries a `messageId`. Consecutive chunks of one kind share it. A new message, with a new ID, starts at a chunk of the other kind, at each model step, and after a tool call or compaction update between chunks, so text after a tool call is a new message. The provider stream-reset notice is a thought message of its own. Message IDs are the daemon's, and a prompt's `/compact` result is a message of its own. Notices sent as agent messages get IDs Rho mints. See [Load and replay](#load-and-replay) for replayed IDs.

### Tool kinds and locations

A `tool_call`'s `kind` follows what the tool does: `read`, `search`, `edit`, `execute`, or `fetch`. A read that names no file, such as a search of saved sessions, and every MCP tool are `other`. An `apply_patch` call whose every file section deletes a file is `delete`, and one whose every section moves a file is `move`; mixed patches are `edit`. `todo` calls are `think` and `exit_plan_mode` calls are `switch_mode`. Other tools are `other`.

`locations` are absolute paths, resolved against the session's `cwd`. `line` is 1-based on v1 and v2 alike, as ACP defines it: line 1 of a file is `1`. A `read_file` call with an `offset` names that line. When a call finishes, its final `tool_call_update` replaces the locations with what the result points at: each file an edit or `write` changed, at its first changed line (no line for new or emptied files), or the first 20 files a `grep` matched, at each one's first shown match. Zed opens every location it gets, and its own grep sends at most 20. Other results keep the started locations.

### File diffs

Successful `write` and edit-tool calls include ACP `diff` content with an absolute `path` and the complete `oldText` and `newText`. New files omit `oldText`; deletions use empty `newText` and carry `_meta: {"rho/fileDeleted": true}`, which tells them from a file emptied in place. Moves appear as a deletion of the source and a creation of the destination, which carries `_meta: {"rho/movedFrom": "<source path>"}`. The normal text result stays alongside the diffs. If a write cannot read the existing file as UTF-8, it keeps the text notice instead of inventing original contents. Tools that supply only a unified patch send that patch as text, not as `newText`.

### Cost

`usage_update` carries the session's cumulative `cost` in `USD`, read from Rho's usage ledger, the same record `/spend` reports.

- The total covers every provider request the session made, including retries, compaction, titles, advisor calls, and the session's direct subagents.
- Each request is priced like `/spend`: the cost the provider reported, or else the cached models.dev price.
- Because the total comes from the ledger, it carries across Rho restarts and `session/load`, and no request is counted twice.
- `cost` is omitted until at least one request has a price, so unpriced and local models never show a made-up `0`. After that, it is the sum of priced requests, as in the TUI statusline; requests on unpriced models add nothing.
- A proxy route without its own catalog price borrows the price of another route for the same model only when this session also used that route, so the total can differ slightly from `/spend`.

### Compaction

A `compaction_update` card opens `in_progress` and ends `completed`, `failed` with the error, or `cancelled`. A card still open when its prompt ends, including one whose prompt fails, closes the same way. Cards carry no `summary`, which ACP reserves for retained summary content; the before and after token counts arrive in `usage_update`. Each compaction gets an ID of its own, random live and derived from where it was saved on replay, so hosts that keep their transcript across reconnects never update an earlier card. A replayed compaction arrives as one `completed` card. Hosts that do not advertise compaction see a live compaction only as the drop in `usage_update`, and a replayed one as a notice with its before and after counts.

### Titles

As in the TUI, Rho asks its [title agent](/configuration#internal-agent-models) for a short title as a session's first prompt starts, unless the session already has one, and saves it for `session/list`, `/resume`, and `rho sessions`. The title is made beside the turn, from the first message and its images, so `session_info_update` usually goes out seconds into that prompt, well before its response, and a first turn that is cancelled or fails is still titled. A failed title sends nothing, and the session stays listed by its first message.

A title that lands after this host closed the session is saved but not sent; `session/load` sends it at the end of its replay. Rho does not send `updatedAt`; `session/list` reports it.

## Config options

`session/new` and `session/load` advertise these `configOptions`, all selects except `fast_mode` on hosts that support boolean options. Hosts change any of them with `session/set_config_option`.

| ID | Category | Values | Present when |
| --- | --- | --- | --- |
| `mode` | `mode` | `bypass`, `auto`, `allow_edits`, `plan`, `supervised` | Always, as the first entry |
| `model` | `model` | `provider/model` | Always |
| `thought_level` | `thought_level` | `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`, filtered to the model | The model has configurable reasoning |
| `fast_mode` | `model_config` | `on` (Fast), `off` (Normal); `true`/`false` on boolean hosts | The model supports fast mode |

Every change applies to later prompts in the daemon session and keeps the conversation. Every client attached to the session gets the changed options. None rewrites `config.toml`. The session keeps its settings across reloads and daemon restarts; a setting it can no longer take, such as a model whose credentials are gone, falls back to config. See [Load and replay](#load-and-replay) for `/agent:` sessions.

### Mode

The modes go out twice with the same IDs: as the legacy `modes` field and as the `mode` option. Per ACP, hosts that support config options ignore `modes` and use `mode`; older hosts use `modes`. `session/set_mode` and `session/set_config_option` on `mode` change the same state. A new session starts in the configured mode.

Write grants carry over the same way they do in the TUI. Switching to `auto` fails with invalid params unless a classifier model is configured.

### Model

Options are the TUI picker's catalog list: favorites first, value IDs `provider/model`, and the full `provider/model` ID as the description. Labels stay short so host pickers do not truncate them:

- The catalog name when one is known (`GPT-6 Sol`), else the bare model ID.
- When two rows would share a label, each gets its provider appended (`Grok 4.7 (xai)`).
- When one provider gives several models the same name, those rows show their model IDs instead (`gpt-5.6-sol`, `gpt-5.6-sol-pro`).

Re-selecting the current value, including an off-catalog current model, is a no-op success. A switch uses the TUI's conversation-switch path: it renegotiates reasoning, rebuilds compaction, updates later delegated agents, and appends the model-switch context line when history is not empty. After a switch, `thought_level` follows the new model.

### Reasoning

Value IDs are Rho reasoning IDs, filtered to what the current model advertises. Labels are capitalized for display (`xhigh` shows as `Extra high`). Models without configurable reasoning omit the option, so hosts show no control. Config sets the starting value.

### Fast mode

`fast_mode` is the ACP counterpart of the TUI's `/fast`: on sends later turns on the priority service tier, and off uses the standard tier. Turning it on for a model without fast mode is rejected. Typed `/fast` is not an ACP command.

Its shape depends on the host, because ACP only allows boolean options for clients that advertise them. A host that advertises `clientCapabilities.session.configOptions.boolean` at `initialize`, such as Zed, gets a `boolean` option and sets it with `"type": "boolean"` and a boolean `value`. Other hosts, such as T3 Code, get a select with values `on` (named Fast) and `off` (named Normal). A value in the other shape is rejected with invalid params.

A model switch keeps the setting, as in the TUI. Switching to a model without fast mode drops `fast_mode` from the list and the tier has no effect there; switching back advertises it again with the same value. A new session starts from `fast_mode` in `config.toml`.

### Settings during a prompt

As ACP allows, hosts can send `session/set_mode` and `session/set_config_option` at any time, including while a prompt runs. A running prompt keeps the mode, model, reasoning, and fast mode it started with.

- A change sent while a turn is running, this host's or another client's, or while a cancelled turn winds down, waits in the daemon for that turn to end, then applies and responds. It takes effect from the next prompt.
- Changes apply in the order they arrive, and a `session/prompt` sent after `session/cancel` queues behind them. Hosts that interrupt to send a message with new settings, such as T3 Code, keep those settings this way.
- A change the daemon took applies even if the host closes the session before the response.

## Permissions

When a tool needs approval, Rho sends `session/request_permission`. The host's choices map to allow once, allow for this session, and reject.

The daemon puts each approval and question to every client attached to the session. The first answer wins, and Rho withdraws the request from the other hosts with `$/cancel_request`. A request waits until someone answers it or the turn ends; a host that disconnects leaves it open, and a host that loads the session later is asked again. A host that cancels or fails the request leaves it open too, for another client or `session/cancel`.

### Leaving plan mode

In `plan` mode the model gets the `exit_plan_mode` tool, as in the TUI. It sends the finished plan as a `session/request_permission` on the tool's card, with kind `switch_mode` and the plan as content. Every ACP host answers permission prompts, so this does not need [questions](#questions).

The options approve into a mode, with mode IDs as option IDs: `allow_edits`, `supervised`, `bypass`, and `auto` when a classifier model is configured. A final `keep_planning` option rejects. Hosts draw this prompt their own way: Zed lists every option, and T3 Code picks the first option of each kind it shows, `supervised` (allow once), `allow_edits` (allow always), or `keep_planning`.

An approval applies when the proposing turn completes. Rho switches the session to the chosen mode, sends `current_mode_update` and the changed `config_option_update`, and runs the implementation turn in the same `session/prompt`, which ends after that turn.

- If the proposing turn is cancelled or fails, the approval is dropped with a notice.
- A `session/cancel` that arrives after the turn ends but before the switch drops it too, and the prompt ends `cancelled`.

To give feedback instead, choose keep planning and reply in the next message.

## Questions

When the host advertises `clientCapabilities.elicitation.form`, as Zed and T3 Code do, the model gets the `questionnaire` tool and MCP servers may [ask through Rho](/integrations/mcp#questions-from-a-server). Each question goes to the host as a form-mode `elicitation/create` scoped to the session and to the asking tool call. Sessions opened by hosts that do not advertise it get no `questionnaire` tool, and an MCP server's question to them is declined, so nothing waits on a form the host cannot draw. Such a host leaves a question in a session another client opened to that client.

Each question becomes one property keyed by its ID:

| Question | Property |
| --- | --- |
| Single choice | `string` with both `enum` and titled `oneOf` |
| Multiple choice | `array` of titled choices |
| Yes/no | `boolean` |
| Free text | `string` |
| Choice that also accepts free text | The choice, plus an optional `string` property `<id>.other`. A typed answer replaces a single choice and joins a multiple choice. |

A short question header becomes the property `title` and the full question its `description`. Pre-selected defaults go out as `default`. Properties go out in ID order, which hosts such as Zed follow, not in the order the questions were asked.

The host's answer maps to the asking tool:

| Host response | Result |
| --- | --- |
| `accept` | The answers. Content that does not answer the questions, such as a missing required answer or an unknown choice, counts as `decline`. |
| `decline` | The tool call fails with "the user declined to answer"; the model continues. |
| `cancel` | The tool call fails with "the user dismissed the question without answering"; the model continues. |

`session/cancel` withdraws an open form with `$/cancel_request` and ends the prompt `cancelled`.

### T3 Code forms

T3 Code (`clientInfo.name` `t3-code`) reads only a top-level `enum`, accepts free text on every question, and requires an answer to each one. Rho sends it one `string` property per choice question, with the choice labels as `enum` and no `<id>.other` companion.

- Answers may name a choice by label or value; an exact label wins.
- A multiple choice is typed as a list separated by commas, or, when a choice label contains commas, by another character that no label contains (semicolons first). The form's description names the separator. If the labels leave no such character, the question takes one typed choice.
- Free text for a question that accepts only its listed choices counts as `decline`.

## Workspace roots

Hosts with several workspace roots, such as a Zed multi-root workspace, send the extra roots with `session/new`, `session/load`, and `session/resume` as `additionalDirectories`. `cwd` stays the primary workspace. Each extra root joins the session as an [added directory](/tools-workspace#additional-workspace-directories), the same as `--add-dir`: reads there count as workspace reads in every permission mode, and its `AGENTS.md` chain loads. Directories passed to `rho acp --add-dir` apply to every session on top of the host's roots.

- Each entry must be an absolute path to an existing directory. A request with an empty, relative, missing, or non-directory entry fails with invalid params and no session starts.
- As with `--add-dir`, a root inside `cwd` or inside another root adds nothing, since it is already in scope.
- A `null` list counts as empty, but an entry that is not a string, such as `null`, fails the request with invalid params, following the ACP schema.

The roots are saved with the session, so `rho -R` restores them, and `session/list` reports them as `additionalDirectories`, which include directories passed to `rho acp --add-dir` when the session ran. They stay with the session across reloads and daemon restarts. A `session/load` or `session/resume` that reopens the session in the daemon adds the roots it sends to the saved ones that still exist, and one that sends none keeps them. A session the daemon still has loaded keeps the roots it opened with and ignores those the request sends.

## Background results

ACP v1 gives an agent no way to start a turn, so Rho keeps a prompt open instead of waking an idle session. A v2 connection starts turns of its own instead, as [Background work on v2](#background-work-on-v2) describes, so the rules below about prompts held open apply to v1. Under `--t3code` this changes as described in [Wake on background results](/integrations/acp/t3-code#wake-on-background-results). Background work runs in the daemon, so on v1 it outlives the host closing the session.

- A result that arrives while a prompt is running reaches the model at its next step.
- If the model ends its turn while a delegated agent Rho runs, or a workflow or background process started during that prompt, is still running, the prompt stays open and the model continues in it once that work finishes. Those agents hold the prompt open whichever prompt started them. Processes left over from earlier prompts do not; their results arrive at the next prompt.
- `/workflow:` ends its prompt without waiting. The run's result reaches the model at the next prompt, which does not wait for a run still going.
- Cancelling stops the wait, not the work. The next prompt waits for the agents Rho runs and delivers their results; processes report in it too.
- A `session/prompt` sent right after `session/cancel` waits for the cancelled prompt to finish instead of failing as busy. Hosts that steer by cancelling and resending, such as T3 Code, can interrupt a waiting prompt without losing its agents.

Each result that reaches the model is also sent as a finished tool call card, the same notification card the TUI shows: a process's outcome, command, run time, and output tail, a delegated agent's result, or a workflow's outcome. A failed process or agent marks its card `failed`. The card's `content` is markdown, with process output in a code fence. Its `rawOutput` is the same text as a plain string with the output unfenced, for hosts such as T3 Code that show tool output as is. These cards are saved with the session, so `session/load` replays them. A background process has no live card while it runs; its card appears once its result is delivered.

## Stop reasons

`session/prompt` ends with one of the ACP v1 stop reasons:

| Stop reason | When |
| --- | --- |
| `end_turn` | The model finished its answer. Commands that run no model turn, such as `/compact` and `/workflow:`, also end this way. |
| `max_tokens` | The model's final turn hit the provider's output-token limit, so the answer may be cut off. Anthropic `max_tokens` and `model_context_window_exceeded`, Chat Completions `length`, OpenAI Responses `max_output_tokens`, and Gemini `MAX_TOKENS` report it. |
| `refusal` | The provider refused or filtered the model's final turn. Anthropic `refusal`, Chat Completions and OpenAI Responses `content_filter`, and Gemini `SAFETY` and other blocking finishes report it. |
| `max_turn_requests` | The run used its model-step budget. |
| `cancelled` | The host cancelled the prompt or closed the session. |

Only the turn that ends the prompt counts. If a turn cut off at the limit still produced complete tool calls, Rho runs the tools and the prompt continues. A refused turn runs none. Any partial answer streams as `agent_message_chunk` before the stop reason arrives.

After `refusal`, the refused prompt and the reply leave the session: the next prompt does not send them to the model, and `session/load` does not replay them. The session file keeps them as an abandoned branch, which the TUI's `/tree` shows. A refused turn that ran tools, or that took steering or background results, is kept instead, because its effects already happened. This matches Zed, which removes a refused prompt from its thread unless a tool finished during that turn.

A refusal with no text at all is a failure instead, and the prompt fails with a JSON-RPC error that says the provider's content filter stopped the answer. So is an OpenAI Responses `response.incomplete` for any other reason, or at the output limit before any text; the error names the reason. Rho does not send a refused request again.

## Commands

Right after each `session/new`, `session/load`, and `session/resume` response, Rho sends an `available_commands_update`. Hosts show it as their command menu and send a picked command back as `/name args` prompt text. The commands are listed in [Commands](/integrations/acp#commands).

The daemon checks both menus, commands and skills, at the end of each turn and after an agent rebind. Skills, prompt templates, workflows, and agent definitions added between prompts or by a turn's tools appear on the next check. Unchanged menus are not resent, and nothing watches the filesystem while the session is idle.

- `/compact` runs no model turn. It shows as a compaction card on hosts that advertise compaction, then the compacted context's fill in `usage_update`, then what it did as an agent message.
- `/agent:<name>` is accepted only by a session with no conversation yet; a later one fails with invalid params. A host that starts a Rho child session itself can bind it to an agent this way.
- `/workflow:<name>` ends the prompt without a model turn and adds the run ID to context. Inputs are one JSON object; omitted inputs use their defaults.
- Other TUI commands fail with invalid params naming the command. Text that names no command, such as `/usr/bin` or an unknown template, reaches the model unchanged.

### Per-call model

For a one-call model selection, a fresh session also accepts `/agent:<name> --model <reference> -- <task>`. The `--` delimiter is required; the task may span paragraphs and keep attached images. `/agent:<name> -- <task>` keeps option-like task text literal. The selection follows the same catalog, alias, auth, and permission rules as [`agent.model`](/subagents#per-call-model-selection).

- The child identity and effective selection are saved together before the first model-selection update reaches the host, even before the first provider request.
- `session/load` restores the effective provider, model, and auth profile, including any later model switch, without changing the agent definition or its identity. Adding optional credentials later does not replace a saved keyless profile.
- A later user-driven model switch supersedes the saved override immediately, including a reload before the next prompt.
- A switch that violates the child's definition constraints, such as required fast-mode support, is rejected before changing the session.

### Skills

When the active agent has the `skill` tool, the update also lists one `$<name>` command per discovered [skill](/skills), using the skill's description. Rho leaves out names a host would read as amounts, such as `$20k`.

A turn that mentions known skills as whitespace-delimited `$<name>` tokens loads each of them before the first model request, following the TUI's [mention rule](/skills#load-a-skill-yourself). A prompt that starts with `/$<name>`, as a client that prefixes every picked command with `/` sends it, loads that skill first; a session without the `skill` tool refuses it. Any currency symbol works as the sigil. Every mentioned skill loads once, in mention order, as one batch of `skill` tool calls, and the host sees one `tool_call` update per skill.

## MCP servers

Rho starts MCP servers from its own config, plus the `mcpServers` the host sends with `session/new`, `session/load`, or `session/resume`. Host servers belong to that session only, and are never saved, since their environment and headers may hold secrets. A load or resume connects them only when it reopens the session in the daemon; a session the daemon still has loaded keeps the servers it opened with. A host server replaces a config server with the same name.

- stdio servers start with the host's command, arguments, and environment.
- HTTP servers connect over Streamable HTTP with the host's headers. The URL must be HTTPS or a loopback address.
- SSE servers are skipped with a warning.
- Host servers cannot request sampling.
- Servers may ask the user questions only when the host advertises form elicitation; see [Questions](#questions).
- When an entry names an environment variable or header twice, the last value wins.
- An entry with an invalid name, empty command, or unsafe URL is left out instead of connected. It still claims its name: a config server with that name stays disconnected for the session rather than connecting with the config's endpoint and credentials.

`rho acp` is not itself an MCP server. See [Model Context Protocol](/integrations/mcp).
