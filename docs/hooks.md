---
title: Hooks
---

Hooks let you run your own programs when Rho does something, and let one of
those programs stop a tool call. They are the rails for local automation: policy
and observation, not a workflow engine. If you want multi-step orchestration,
use a Rho workflow.

A hook is an ordinary executable. Rho sends it one JSON event on stdin. For the
one blocking event, the program answers with a JSON decision on stdout.

```mermaid
flowchart LR
    event[Rho event JSON] --> hook[Hook program]
    hook -->|before_tool_use| decision[continue or deny]
    hook -->|other events| observe[Observe only]
```

## Files

```text
~/.rho/hooks.toml           user hooks, always eligible
<project>/.rho/hooks.toml   project hooks, only when the workspace is trusted
```

Preferences stay in `config.toml`. Hook policy lives only in `hooks.toml`,
because "which model do I prefer" and "which programs may Rho run" are different
trust questions.

A daemon client, such as a settings screen, lists these files and the hooks they
define without a session through
[`rho/hooks/list`](/protocol#configured-mcp-servers-and-hooks), reads or
replaces the user's file as text through
[`rho/hooks/file/get` and `rho/hooks/file/set`](/protocol#the-user-s-hooks-file),
and adds, edits, or removes one hook of the user's or a project's file
through
[`rho/hooks/config/get` and `rho/hooks/config/set`](/protocol#editing-hooks-one-at-a-time).

## A first hook

```toml

# ~/.rho/hooks.toml
version = 1

[[hook]]
id = "deny-force-push"
on = "before_tool_use"
tools = ["bash", "powershell"]
command = ["/home/you/bin/deny-force-push"]
timeout = "2s"
env = ["MY_HOOK_TOKEN"]

[[hook]]
id = "fmt-rust"
on = "after_tool_use"
tools = ["str_replace", "apply_patch", "edit", "write"]
command = [".rho/hooks/fmt-rust"]
timeout = "5s"
```

`deny-force-push` might be:

```sh
#!/bin/sh
event=$(cat)
if printf '%s' "$event" | grep -q 'push --force'; then
  printf '{"version":1,"decision":"deny","reason":"force push is not allowed here"}'
else
  printf '{"version":1,"decision":"continue"}'
fi
```

Run `/hooks` in the interactive TUI to reload hooks and open a single-pane
overlay showing exactly what each one will execute, and the latest failure of a
hook that failed in this session. A blocking hook that fails denies the tool
call instead, which shows why. Press Enter or Esc to close.
A session otherwise keeps the hooks it loaded when it opened: editing a hooks
file changes nothing until `/hooks` reloads it or the session is opened again.
While a hook that blocks tools is wrong, `/hooks` keeps the hooks the session
runs and shows [what is wrong](#when-something-is-wrong). Hooks of a kind (blocking `before_tool_use`, or observing) the session
started without load only when it is opened again, and until then `/hooks`
says so and reloads nothing. Clients of the
[daemon protocol](/protocol) reload with `rho/session/hooks/reload`; reading
the session's hooks report never does.

A hook you save in Rho UI's settings also reaches the sessions that are open,
each once its turn has ended. Only that hook does: an edit someone else, or an
agent, made to the file waits for `/hooks`.

## Fields

| Field | Rule |
| --- | --- |
| `version` | Required. Only `1` is understood. |
| `id` | Required. ASCII letters, digits, `-`, `_`, `.`. Unique within its file. Across files, hooks are named `user:<id>` and `project:<id>`, so a project cannot break your configuration by shipping a colliding ID. |
| `on` | Required. One of the delivered event names below. |
| `tools` | Optional, and only for the two tool events. Exact canonical tool names, or one trailing `*`. Omit it to match every tool, but see [MCP and OpenAPI tools](/integrations/mcp#what-holds-these-tools). |
| `command` | Required. Argv only; there are no shell strings. If you want a shell, say so: `["/bin/sh", "./.rho/hooks/x.sh"]`. |
| `timeout` | Required, for example `2s`. Must be positive and at most 10 minutes. |
| `env` | Optional list of environment variable **names** to pass through. |
| `enabled` | Optional, `true` by default. `false` keeps the hook in its file without running it. It is still validated, so turning it back on cannot surface a new error. Needs rho 3.10; older rho rejects the whole file, so rho writes the key only when false. |

## When something is wrong

Something wrong in one hook, such as an unknown key or a missing `timeout`,
switches off only that hook. A file that cannot be read, or is not valid TOML,
switches off only its own hooks. Every other hook runs, and a project's file
never affects yours.

Rho tells you which file, which hook, and what is wrong:

- The TUI says it as a session opens and shows `hook missing` above the message
  box until it is fixed. Fix the file, then run `/hooks`. A session or
  subagent it started keeps the warning there until it ends, or until you run
  `/hooks` in that session too.
- `rho run` and `rho workflow run` print it on stderr, and what their subagents
  found as they end.

A hook that blocks tools (`before_tool_use`) may be the reason you let a run
work alone. So while one is wrong, or Rho cannot tell whether one is, a session
with nobody there does not start, and says why: a trigger's run, `rho run`
without a terminal or in CI, `rho run --detach`, a session a linked machine or
`rho mcp serve` starts, one that answers in a Discord channel, and one Rho
opens by itself. The same goes for a closed session that `rho attach` opens,
and one you start or message from the TUI's list of sessions, as neither shows
a warning. A session an agent starts follows the session that started it. Once
the file is right, the next one starts.

The Rho chat with the [bot](/bot) does open, with the warning, so that what it
asks you still reaches you. Until the file is right, only you can prompt it, and
no work of the bot starts.

## Events

Delivered at schema version 3. Most events are observational. Only
`before_tool_use` can stop work.

```mermaid
flowchart TD
    session[session_started] --> tools[tool calls during runs]
    tools --> before[before_tool_use blocking]
    before --> after[after_tool_use]
    after --> runEnd[run_completed or run_failed]
    tools --> asked[input_requested]
    runEnd --> sessionEnd[session_completed or session_failed]
    tools --> workflow[workflow_* observational events]
    triggers[a trigger, outside any session] --> held[trigger_held]
```

| Event | Kind | Fires |
| --- | --- | --- |
| `session_started` | observational | when a session is created |
| `before_tool_use` | **blocking** | before a capability-bearing tool call is authorized |
| `after_tool_use` | observational | when a tool call resolves, successfully or not |
| `run_completed` | observational | per run, when the run ends normally |
| `run_failed` | observational | per run, when the run ends in an error |
| `input_requested` | observational | when a run waits for a person: an approval, a plan approval, or questions |
| `session_completed` | observational | when the session ends normally |
| `session_failed` | observational | when the session ends after a failure |
| `workflow_started` | observational | when a frozen workflow run starts |
| `workflow_node_started` | observational | when a workflow node attempt starts |
| `workflow_node_finished` | observational | when a node attempt reaches a typed terminal outcome |
| `workflow_completed` | observational | when a workflow succeeds |
| `workflow_failed` | observational | when a workflow ends in denial, failure, or a blocked state |
| `workflow_cancelled` | observational | when cancellation intent ends a workflow |
| `trigger_held` | observational | when something keeps a trigger from running. Only in your own hooks file |

`run_completed` and `run_failed` are what you want for "tell me when the agent
finishes". In an interactive session, `session_completed` fires at exit, which
can be hours after the last run.

`input_requested` is what you want for "tell me when the agent needs me". A
[daemon](/daemon) session's turn keeps waiting with no client attached, so a
hook that sends a phone or desktop notification is how you hear about it. It
fires in daemon and ACP sessions, and for questionnaires from delegated
subagents. `rho run` has nobody to ask, so it never fires there. The
interactive TUI's own approvals and questions do not fire it yet; the TUI
notifies through the terminal instead (see `notifications` in
[Configuration](/configuration)).

`trigger_held` tells you that a [trigger](/tools-workspace/triggers) needs a
look:

- **Its check failed:** at once.
- **Its session can't be opened:** once Rho waits a full hour between two tries,
  about an hour after the first. At the first failed try if the trigger is
  paused or runs only by hand, as nothing tries again by itself. At once if
  the session closed before it read the run, or Rho gave the run up.
- **A run that was due is held back by the limit of runs in 24 hours:** at most
  once in 24 hours for each trigger. It goes on by itself later.

You hear of each problem once, also when Rho restarts. If Rho stops before the
hook ended, that one is lost: Rho doesn't run the hook for it again. A failed
check is over once a check goes through, and a session that can't be opened once
a session takes a run. After that, you hear of it again.

The [daemon](/daemon) runs these hooks, not a session, and reads your hooks file
each time. They get the environment of your login shell, and a `rho` they run
reaches that daemon. When one fails, the daemon's log says so. A project's hooks
file can't have this event: Rho says so and skips that hook.

An older Rho doesn't know `trigger_held`. **Rho 3.34 and older then run none of
your hooks, also not those that block tools**, and say so only in the log. Rho
3.35 skips only this hook, but can't tell whether it blocks tools, so sessions
with nobody there [don't start](#when-something-is-wrong). Add it once every Rho
that reads the file knows it.

`before_tool_use` fires per capability request, so it sees tool calls that ask
for filesystem, process, network, skill, or instruction authority. A tool that
requests no capability has nothing to gate. `after_tool_use` reports the first
capability that call passed to authorize, and `null` when it never did.
Multi-capability calls still emit one `before_tool_use` per request; the after
payload reports only the first. Policy denials still include the request.

The [title agent](/configuration#internal-agent-models) reads the workspace in
a session of its own to name a session or a delegated run. Its reads go through
`before_tool_use` like any other, so a hook that denies a read denies it there
too. No observational event fires for that session.

### Canonical tool names

The `tools` matcher accepts only these names. They are part of the hook
contract and do not change with which tools a given run enables:

`agent`, `agents`, `apply_patch`, `bash`, `exit_plan_mode`,
`fetch_content`, `get_search_content`, `glob`, `grep`, `list_dir`, `powershell`,
`process`, `questionnaire`, `read_file`, `rho`, `skill`, `str_replace`, `todo`, `web_search`, `write`.

A build with the default `browser` feature adds the [browser tools](/tools-workspace/browser):
`close_tab`, `find`, `get_page_text`, `list_tabs`, `navigate`, `new_tab`,
`read_console`, `read_network`, `read_page`, `screenshot`, `scroll`, `scroll_to`, `switch_tab`, `wait`, `zoom`.

Each session exposes one file edit tool, `str_replace` or `apply_patch`,
chosen by [`behavior.edit_tool`](/configuration#edit-tool) and the active
provider. List both in a hook that should see every file edit. A hook that
names only some of them shows a warning in `/hooks` and `rho(action="hooks")`.

Hooks cannot name the tools of an [MCP server](/integrations/mcp) or an
[OpenAPI source](/integrations/openapi) yet.

## Protocol reference

Event JSON, blocking decisions, pipeline order, environment variables, bounds, diagnostics, and release limits:

[Hook protocol](/hooks/protocol)
