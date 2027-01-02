---
title: Background processes
---

Parent: [Tools and workspace](/tools-workspace).

The `process` tool runs a shell command in the background inside the current
Rho instance. Start it, poll retained output with a cursor, and stop it when
done. Use this for long-running servers, watchers, and other work that should
outlive a single foreground `bash` or `powershell` call.

An agent can give `process` on `start`, `bash`, or `powershell` a short
`title`, such as “Build Rho UI”. If the command runs in the background,
clients can show that name alongside the command. Rho keeps the name with
the job, so leave secrets out of it.

The [daemon](/daemon) owns these processes, so they run on after you quit the
terminal UI. `rho daemon stop` stops them. On Linux and macOS, tasks and services started
with `process` in a saved session survive a daemon restart, update or crash,
also when the session runs on Claude Code or another runtime that is served the
tool, and a switch from Rho to Claude Code. They keep the same id and output cursor. Without a
[daemon](/daemon) for 30 minutes, the helper stops the command. A shorter
command timeout still applies. Output stays in memory, not in a log file.

The interactive TUI shows live
processes in the activity rail as command, freshness (`running`, or `quiet …`
after 60s of silence), and elapsed time. It does not show the short process
id. A finished job keeps its exit verdict until its result reaches the
transcript, then leaves in the same repaint as the result card. Click a row
to read its captured stdout and stderr, or run `/background` to list, read, and
stop them from the keyboard. See
[Background work](/interactive-tui/activity#background-work).

```mermaid
flowchart TD
    start["start: command"] --> id[process_id]
    id --> poll["poll: cursor + optional wait"]
    poll --> out[Retained stdout and stderr]
    out --> more{Need more output?}
    more -->|yes| poll
    more -->|stop or done| stop["stop: process_id"]
    stop --> done[How it ended, and its last output]
    id --> stop
```

## Commands that take long

A `bash` or `powershell` call waits up to 2 minutes for its command. A command
that takes longer goes on as a `process` task, so that one that hangs doesn't
hold the agent. It is the same command with the same output; nothing starts
again. The call returns the output so far, that the command still runs, and its
`process_id`. From then on it is a task like any other: it shows in the list of
background work, `poll` and `stop` reach it, and its end is delivered to the
agent.

A client can also request **Send now** for a message waiting to steer the
turn. That moves the shell commands running now to the background early,
including ones inside `codemode`. The script and other tools still run to
completion. In a bot's private chat, your steer does this automatically.

- **A command that prints nothing for 30 minutes** after that is reported to the
  agent once, so that it can check or stop it. Tasks started with `process` are
  never reported this way.
- **`timeout_seconds` still holds.** It counts from the start of the command and
  kills it then, before or after the 2 minutes.
- **Stopping the turn** kills a command its call still waits for. One that
  already went to the background goes on; stop it from the list. It also goes on
  when you switch to plan mode.
- **The limit of 16 live processes** doesn't stop it, since the command runs
  already. It does count for the next `start`.
- **Only agents that have the `process` tool too** get this. For others a call
  waits until its command ends, since they couldn't poll or stop it.
- **Hooks** see the end of the call, with `process` as `null`, as the command
  hasn't exited.

## Actions

| Action | Required | Optional | Result |
| --- | --- | --- | --- |
| `start` | `command` | `title`, `kind` (`task` or `service`, default `task`), `timeout_seconds` (≥ 1) | Compact snapshot with `process_id`, `command`, and early output |
| `poll` | `process_id` | `cursor`, `wait_seconds` (0–30) | Compact snapshot of retained output from the cursor |
| `stop` | `process_id` | | How the process ended, for a task |

### `start`

Launches the command through the platform shell with:

- working directory set to the workspace root
- stdin closed
- stdout and stderr captured on pipes
- the same user permissions as Rho

Returns a compact text snapshot that includes `process_id` and `command`. Optional
`timeout_seconds` bounds how long the process may run before Rho marks it timed
out and stops the tree. As after a [`stop`](#stop), Rho then reads its output for up
to 2 more seconds, also when the process itself exited before and only its output
is still open. Optional `kind` says whether the session waits on the
process; see [Tasks and services](#tasks-and-services).

### Tasks and services

| Kind | For | Waits | Exit |
| --- | --- | --- | --- |
| `task` (default) | Builds, test suites, training runs | Holds the turn that started it where the host cannot wake an idle session (such as `rho run`) | Delivers the result and wakes an idle session |
| `service` | Dev servers, watchers, anything you will not wait on | Never holds a turn or keeps a session from settling | Delivers the result at the next boundary of any turn, or through `poll`; never wakes the session |

Both kinds show in the activity rail, keep the session loaded while they run,
and stop at shutdown. Where `keep_warm` is offered, it applies only to tasks:
`start` rejects `keep_warm` on a service before anything spawns.

### `poll`

Reads retained stdout and stderr. Pass the previous `next_cursor` as `cursor` so
you do not re-read the same chunks.

- `wait_seconds` may block briefly (0–30, default 0) for new output.
- Retention is bounded. If the requested cursor is older than the retained
  range, the snapshot reports that and advances from what is still held.
- `output_pending` is true when more retained output exists past the returned
  window.
- `truncated` is true when output was dropped under the byte or chunk caps.

### `stop`

Requests termination of the process and
[what it started](#what-ends-with-a-command), not only the direct child. On Unix, Rho waits a short grace
period, then force-kills if needed. Windows terminates the job immediately.

For a task, `stop` waits for the end and answers with it: the final state, the
exit code or signal, how long it ran, and up to the last 4 KiB of output that no
`poll` returned. If that leaves some out, the answer names the cursor that reads
all of it. This exit is not delivered again, so it doesn't wake the session. A
task that exited by itself just before the stop reached it is `exited`, not
`terminated`.

Once the task ended, Rho reads its output for up to 2 more seconds, as it does
after a [command that took long](#commands-that-take-long) ended by itself. A
program that keeps running, such as one with a session of its own, can hold it
open longer; `detail` then says that Rho stopped reading.

If the task still runs after 7 seconds, the answer says so, and the exit is
delivered when it comes. The same goes for a call cancelled while it waits: the
stop goes on.

For a service, `stop` answers `stop requested` at once, as its exit never wakes
the session. A stop from the activity rail or another client doesn't wait
either; the model gets that exit as any other.

## What ends with a command

When you cancel a `bash` or `process` command, it reaches its time limit, or the
daemon stops, Rho also ends what the command started: its process group, on
Linux also what `timeout` or job control moved to another group, and on Windows
its job object. When a command ends by itself, only its group or job object is
ended.

`nohup server &` stays in the group, so it ends with its command. Use a
`service`, or on Linux `setsid` if the server must outlive Rho.

## Snapshot fields

`start`, `poll`, and a task's `stop` return compact text, not JSON. Typical lines:

| Line | Meaning |
| --- | --- |
| `process_id: …` | Handle for later `poll` / `stop` |
| `command: …` | The launched command, one escaped line (`\n`, `\r`, `\\`) |
| `state: …` | `starting`, `running`, `exited`, `terminated`, `timed_out`, or `failed_to_start` |
| `next: …` | Pass this as `cursor` on the next `poll` |
| `truncated: first=…` | Requested cursor is older than the retained range |
| `pending` | More retained output exists past this window |
| `exit: …` | Non-zero or failed exit code |
| `detail: …` | Extra detail for failed or forced ends |
| `ran: …` | `stop` only: how long the process ran |
| `signal: …` | `stop` only, on Unix: the signal that ended the process |
| `output: from cursor …` | `stop` only: what polls already returned is left out |
| `start left out: …` | `stop` only: just the end of the output follows; how to read all of it |
| `still running: …` | `stop` only: the process outlived the wait |
| `stdout:` / `stderr:` | Coalesced stream text after a blank line; omitted when empty |
| `kind: service` | `start` only: the process is a service, which does not hold the turn or wake the session |

## Limits

Default manager limits (per Rho instance):

| Limit | Default |
| --- | --- |
| Live processes | 16 |
| Retained process records | 64 |
| Retained output per process | 1 MiB |
| Retained chunks per process | 8,192 |
| Completed-record retention | 30 minutes |
| `poll` wait | 0–30 seconds |
| `stop` grace | 2 seconds |
| `stop` wait for a task's end | 7 seconds, the grace included |

Rho prunes completed records past retention and drops the oldest completed
records when the record cap is hit. Live processes count against `max_live`.

## What this tool is not

The `process` tool does not provide:

- stdin writes after start
- process listing as its own action
- a pseudo-terminal or interactive TUI inside the child
- persistent shells or recovery after reboot
- pane or session orchestration

Commands that need a real terminal, interactive prompts, or durable attachable
sessions belong in a multiplexer such as tmux or Herdr, or in a foreground
`bash` / `powershell` call when the work fits one turn.

## Permissions and safety

`process` requests the Process capability. [Permission modes](/configuration/permissions)
can deny it (`plan`), classify it (`auto`), or ask first (`allow_edits` and
`supervised`). The `allow_edits` free-write skip covers workspace file writes
only; process execution always needs approval. They do not add an
operating-system sandbox. The child still runs with the current user's rights
and can affect files inside or outside the workspace the same way a shell in
that account could.

Foreground `bash` and `powershell` are separate tools for work that should
finish inside one tool call; a command that doesn't [goes on in the
background](#commands-that-take-long). Prefer `process` when you need to keep a command
running across turns and read its output later.

## Related

- [Tools and workspace](/tools-workspace) - workspace root and capability model
- [Permission modes](/configuration/permissions) - plan, auto, allow_edits, and supervised
  process policy
- [Workflow runtime](/workflows/runtime) - host-only `workflow_command` for
  frozen workflow steps (not the agent `process` tool)
