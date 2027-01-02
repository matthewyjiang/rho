---
title: Hook protocol
---

Parent: [Hooks](/hooks).

This page covers event payloads, decisions, pipeline placement, environment, bounds, and diagnostics.

## The event a hook receives

One bounded JSON document on stdin:

```json
{
  "schema_version": 3,
  "event": "before_tool_use",
  "event_id": "0d1f…",
  "timestamp_unix_ms": 1730000000000,
  "identity": {
    "session_id": "…",
    "parent_session_id": null,
    "run_id": "…"
  },
  "host_labels": {},
  "workspace": { "root": "/home/you/project" },
  "bounds": { "truncated": false, "fields": [] },
  "payload": {
    "tool": { "name": "bash", "call_id": "call_01" },
    "capability": {
      "operation": "execute_process",
      "working_directory": "/home/you/project",
      "executable": "bash",
      "arguments": ["-lc"],
      "shell_command": "git push --force",
      "environment": "inherit_except"
    },
    "policy": "require_approval"
  }
}
```

Other operations are `read_path`, `write_path`, `discover_instructions`,
`network_access`, `load_skill`, `use_tool`, which is a call of an
[extension's tool](/integrations/extensions#add-tools-for-the-agent) as a whole, with its
`name`, `access` (`read`, `network` or `write`) and `arguments` as JSON text,
and `control_session`, which names the
`action` a tool takes on another agent session (`new`, `prompt`, `steer`, `answer`,
`cancel`, or `done`), the `session`, `null` for one it starts, its `workspace`, and the
`text` it sends. Pausing or removing another session's
[trigger](/tools-workspace/triggers) sends nothing, so there `text` says what is
done, such as ``Remove trigger `ci`. Nothing is sent or started.`` It is `null`
for `cancel` and `done`.

When `trigger` asks to act on another session, a `before_tool_use` hook
that matches `sessions` still sees `tool.name` set to `sessions`. That
includes hooks with no filter and hooks that match both names. Each runs
once. A hook that matches `trigger` but not `sessions` sees `trigger`.
Shell checks use `trigger` and do not match `sessions`.

`after_tool_use` uses the same capability summary for the first request that
call passed to authorize. Multi-capability calls still emit one
`before_tool_use` per request; the after payload reports only the first. The
field is `null` when the call never authorized. Policy denials still include
the request, with `process` set to `null` because the command never ran. This
call authorized, ran, and exited with status 1:

```json
{
  "tool": { "name": "bash", "call_id": "call_01" },
  "capability": {
    "operation": "execute_process",
    "working_directory": "/home/you/project",
    "executable": "bash",
    "arguments": ["-lc"],
    "shell_command": "git push --force",
    "environment": "inherit_except"
  },
  "process": { "exit_code": 1, "stdout": "", "stderr": "! [rejected] main -> main", "truncated": false },
  "status": "failed",
  "failure": { "kind": "execution", "message": "…" },
  "duration_ms": 42
}
```

`process` reports how a process the call ran to completion exited, so a hook
reads the exit code and output instead of parsing the text the model saw. It is
`null` for tools that run no process and for calls that timed out, were
cancelled, never started, or left their command
[running in the background](/tools-workspace/background-processes#commands-that-take-long). `exit_code` is `null` when the process ended
without one, for example when a signal killed it.

Output is cut at two layers. The built-in shell tools give the model the start
of the output up to their output limit, but keep the last 8 KiB of each stream
past that limit for `process`, so the end of a long build still arrives. When
even that is not enough, the middle is dropped and `truncated` is `true`. Past
the hook field bound, each stream then keeps its **last** bytes and is named in
`bounds.fields`. `status` is the tool outcome, not the process outcome: they
usually agree, but read `exit_code` when you need the process's answer.

`input_requested` names what the run waits for, as `approval`,
`plan_approval`, or `question`, and summarizes it in one line: an approval's
operation, its reason and the first line of any text it sends to a session, a
plan's first line, or a questionnaire's title (its first question when
untitled). Like other payloads, the summary carries paths, commands and the text
sent to a session unredacted, so a hook that forwards it to a push service sends
those too. `identity.run_id` is `null`. Answer the request from a client; a hook
cannot.

```json
{
  "kind": "approval",
  "summary": "run git push --force"
}
```

`trigger_held` names a trigger and what keeps it from running:

```json
{
  "schema_version": 3,
  "event": "trigger_held",
  "event_id": "0d1f…",
  "timestamp_unix_ms": 1730000000000,
  "identity": { "session_id": "…", "parent_session_id": null, "run_id": null },
  "workspace": { "root": null },
  "bounds": { "truncated": false, "fields": [] },
  "payload": {
    "trigger": "ci",
    "held": { "kind": "check_failed", "message": "exit status: 1: no network" }
  }
}
```

| Field | Meaning |
| --- | --- |
| `identity.session_id` | The session the trigger sends to. `null` for one that opens a new session each time. |
| `workspace.root` | The folder the trigger opens its new sessions in. `null` for one that sends to a session. |
| `payload.trigger` | The trigger's name. |
| `payload.held` | What keeps it from running, as `held` in the list of triggers: `kind` is `check_failed`, `not_opened` or `limit`. Accept a `kind` you don't know, as later versions may add some. |
| `payload.held.message` | Why, for `check_failed` and `not_opened`. Usually one line, but it can have several, as for a broken `config.toml`. For a check it can hold the last line the check wrote to stderr. |
| `payload.held.until` | For `limit`: when it may run again, in Unix seconds. |

`held.message` is unredacted, so a hook that forwards it to a push service sends
all of it. The trigger's prompt and what its check printed as news are never
in the event.

`parent_session_id` is filled in for delegated Rho subagents. A
`runtime: claude-cli` child does not run Rho's tool loop, so it produces
session-boundary events only.

`host_labels` contains bounded, non-secret labels from the embedding host. It
is empty for standard session events. Tool events from workflow command and
agent nodes include `workflow_run_id`, `plan_digest`, `node_id`, and `attempt`.
`node_id` is the task instance ID, such as `s0.review` for a root task.
SDK hosts can supply other labels, so handlers must allow unknown keys. A label
that exceeds a bound is shortened and named in `bounds.fields`.

Workflow lifecycle events come from the app, not `rho-sdk`. They use the same
trusted command runner, queue, bounds, diagnostics, and project trust rules as
the other observational events. Their payloads contain only a workflow run ID,
plan digest, and, when applicable, a node ID, attempt number, typed outcome,
duration in milliseconds, and artifact references. They do not contain prompts,
credentials, ambient environment values, or full node output.

Node outcomes are `success`, `failure`, `denial`, `cancellation`, `skipped`, or
`blocked`. A terminal workflow event reports `success`, `denial`, `failure`,
`blocked`, or `cancellation`, as applicable.

Workflow hooks cannot schedule a node, change a plan, grant authority, or supply
a workflow value. Rho does not parse their stdout. A hook crash, timeout, or any
output from it cannot change scheduler state, a condition, or a template.

Read `bounds` before trusting payload text. A shortened field is named there,
for example `payload.capability.shell_command`.

`shell_command` is the command that runs. When the host rewrote the command the
model asked for, as the [RTK extension](/integrations/rtk) turns `git push --force` into
`rtk git push --force`, `shell_command` holds the rewritten form and
`requested_command` holds what the model asked for:

```json
"capability": {
  "operation": "execute_process",
  "working_directory": "/home/you/project",
  "executable": "bash",
  "arguments": ["-lc"],
  "shell_command": "rtk git push --force",
  "requested_command": "git push --force",
  "environment": "inherit_except"
}
```

`requested_command` is absent when nothing was rewritten. A rule about intent,
such as "never push", should read `requested_command` and fall back to
`shell_command`, so the rule does not depend on which rewrites exist:

```sh
command=$(jq -r '.payload.capability | .requested_command // .shell_command // ""')
case $command in
  "git push"*) echo '{"version": 1, "decision": "deny", "reason": "no pushes"}' ;;
  *) echo '{"version": 1, "decision": "continue"}' ;;
esac
```

This pattern only matches at the start, so `RTK_DISABLED=1; git push`,
`FOO=1; git push` and `cd app && git push` get past it. Matching
`*"git push"*` catches those, but also commands that only mention it, and still
misses forms such as `git -C app push`.

A rule about exactly what runs should read `shell_command`. Approvals, including
"Allow for session", always match the command that runs.

### What is never in a payload

Provider credentials, authorization headers, raw process environments, secret
configuration, and URL query strings. A network payload carries the scheme,
host, and path with userinfo and query removed, plus a `query_present` flag.

Paths and shell command text **are** included, because inspecting them is the
whole point of a deny hook. So is `payload.process` output: it is bounded but not
redacted, so it carries whatever the command printed, secrets included. The same
goes for `payload.held.message` of `trigger_held`, which can hold the last line a
trigger's check wrote to stderr.

## Answering a blocking event

A `before_tool_use` handler must write exactly one JSON decision:

```json
{"version": 1, "decision": "continue"}
```

```json
{"version": 1, "decision": "deny", "reason": "force push is not allowed here"}
```

Unknown keys are ignored, so a newer handler keeps working with an older Rho. An
unknown `version` is not ignored.

**Blocking hooks fail closed.** Anything short of a valid `continue` denies:

| Result | Outcome |
| --- | --- |
| valid `continue` | the call proceeds |
| valid `deny` | the call is denied |
| timeout, crash, no output, malformed JSON, wrong schema version, output over the bound | **denied** |

A denial names the hook, so a broken program is survivable rather than
mysterious: `denied: hook \`project:deny-force-push\` timed out after 2s`.

Matching hooks run in configured order, user file first, then project file. The
first denial wins and the rest do not run. The whole dispatch also has a 30
second budget.

Observational handlers do not answer. Their stdout is not parsed, their failures
are recorded and visible, and they never fail a run.

## Where a hook sits in the pipeline

For one tool call, the path is fixed. Hooks sit after workspace policy and
before host approval.

```mermaid
flowchart TD
    resolve[Resolve tool] --> validate[Validate arguments]
    validate --> policy[Evaluate workspace policy]
    policy -->|Deny| denied[Denied by policy]
    policy -->|Allow or RequireApproval| hooks[before_tool_use hooks]
    hooks -->|deny| hookDenied[Denied by hook]
    hooks -->|continue| approval{Approval required?}
    approval -->|yes| prompt[Host approval]
    approval -->|no| exec[Execute]
    prompt -->|allow| exec
    prompt -->|deny| userDenied[Denied by user]
    exec --> after[after_tool_use]
```

A hook can only keep the current decision or make it stricter:

| Workspace policy | Hook result | Outcome |
| --- | --- | --- |
| `Deny` | not consulted | denied by policy |
| `RequireApproval` | `continue` | approval is still required |
| `RequireApproval` | `deny` | denied before the prompt |
| `Allow` | `continue` | the call executes |
| `Allow` | `deny` | denied |

In supervised mode a hook denial happens before you are prompted. In auto mode
it becomes an ordinary tool failure the model reads and can respond to. Hooks
cannot widen workspace policy, sandbox policy, permission mode, or an existing
denial, and they cannot rewrite tool arguments.

## Trust

User hooks are your own files and always load. Project hooks stay off until
you trust projects' hooks, in every project you open. In the terminal, press
`t` in `/hooks`, or choose **Trust projects' hooks** in `/config` under
**Agent**. Either way Rho asks once before turning it on. The setting is in
`config.toml`:

```toml
# ~/.rho/config.toml
[behavior]
trust_project_hooks = true
```

The setting covers every session on this machine, whether you open it from a
terminal, Rho UI, the mobile app, or a linked machine. It counts when a session
opens, so an open session keeps the trust it has until you open it again.
**Until it is on, a project's hooks that block commands don't run either.**
While you have never set it, a new session in a project with hooks tells you
once that they are off.

`RHO_TRUST_PROJECT_HOOKS` overrides the setting for the sessions you open with
it: `1` trusts the project's hooks, and any other value doesn't. A `rho`
command that a session's shell runs is a terminal session of its own and
follows the same rule.

```sh
RHO_TRUST_PROJECT_HOOKS=1 rho
```

- **An app that doesn't know the setting:** its sessions run no project hooks
  unless it sends `RHO_TRUST_PROJECT_HOOKS=1`. An older Rho UI has its own
  switch, and Rho can't tell when that is off.
- **A session that an agent starts:** it follows the setting only if the agent's
  own session trusts its project's hooks. Rho doesn't check this for a session
  started from a linked machine.
- **A session that Rho opens by itself**, such as for pull request news: if it
  trusted its project's hooks, it still does while the setting is on, and runs
  without them once the setting is off. If you have never set it, Rho opens the
  session by itself only if its project has no hooks, and without the trust, so
  hooks added later don't run. Otherwise, open it yourself, or set it either
  way: news that waited then opens the session at once if you set it in Rho UI
  or the terminal, and with the next news if you edit `config.toml`. A
  trigger's run waits for the trigger's next run, or for you to open the
  session.
- **A bridge:** `RHO_TRUST_PROJECT_HOOKS` in the bridge's own environment does
  nothing. Use the setting.

Before you grant trust, read the spawn contract with `/hooks` or
`rho(action="hooks")`. Rho parses valid project definitions for inspection but
keeps them inactive. Diagnostics show the resolved argv, working directory,
timeout, and exact environment for every hook, with `status: "untrusted"` on
project hooks that have not been trusted. A hook whose file sets
`enabled = false` is listed with `status: "off"`. The file's status wins over
the hook's own: an off hook in an untrusted project file is listed as
`untrusted`. `/hooks` and `rho(action="hooks")` list under `missing` each hook
that does not run because something in its file is wrong, for the session and
the sessions and subagents it started, and whether it may block tools.

Project hooks must name their program by path (`./relative` or absolute), never
a bare `PATH` name, so trusting a workspace cannot silently bind whatever `PATH`
happens to resolve to. Relative project paths resolve against the project root
once at load, and diagnostics show the resolved path.

Something wrong in a trusted project's file switches off only the hook it is
in, or the project's hooks if the file cannot be read, and never yours. See
[When something is wrong](/hooks#when-something-is-wrong).

## What a hook program gets

Hook programs run with your authority, outside any agent sandbox, as trusted
user automation. They are not sandboxed with the agent, because a deny hook has
to be able to see and judge what the agent is about to do.

The child environment is not inherited. It contains:

- a fixed base set: `PATH`, `HOME`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TZ` on Unix;
  `PATH`, `SystemRoot`, `SystemDrive`, `ComSpec`, `PATHEXT`, `TEMP`, `TMP`,
  `USERPROFILE` on Windows;
- `RHO_HOME`, set to the rho home of the process running the session, and the
  session's `XDG_RUNTIME_DIR`, which together locate the session's
  [daemon](../daemon.md), so a `rho` the hook runs reaches it;
- in a daemon session and for `trigger_held`, `RHO_DAEMON_RUNTIME_DIR` on Unix:
  where the daemon listens, which a `rho` uses before `XDG_RUNTIME_DIR`;
- `RHO_IN_HOOK=1`;
- whatever names you listed in `env`, when they are set in the parent. A name
  listed here replaces the value above, except `RHO_IN_HOOK`.

A variable that is unset in the parent is simply absent from the child. In a
[daemon](../daemon.md) session, the parent's environment is the session's: the
base set and `env` names are read from the environment of the client that last
opened or prompted it.

`RHO_IN_HOOK` is how recursion is prevented. A hook may legitimately run `rho`;
that nested Rho sees the marker and runs with hooks disabled, so a hook cannot
trigger itself. In a daemon session, the marker that counts is the one in the
environment of the client that opens (or reopens) the session, not the
daemon's: a session a hook's `rho` opens runs without hooks, and a daemon a hook
started automatically does not take the marker, so its other sessions keep
their hooks.

The working directory is the project root for project hooks and the hooks file's
directory for user hooks.

On timeout or cancellation Rho kills the hook and
[what it started](/tools-workspace/background-processes#what-ends-with-a-command).

## Bounds

- Event payloads are capped at 64 KiB, with individual fields capped at 8 KiB
  and every shortened field named in `bounds`.
- Decision output is capped at 8 KiB; more than that denies.
- Captured stderr is capped at 4 KiB and used only for diagnostics.
- Observational events go through a 256-slot queue. When it is full the newest
  event is dropped and the drop is recorded, because waiting would make an
  observational hook block the turn it was only supposed to watch.
- Up to 32 observational handlers run concurrently, so one slow handler does
  not stall unrelated handlers or later events. The cap keeps child-process
  creation bounded.

Full hook stdout and stderr stay out of normal session scrollback.

Workflow identifiers and each artifact reference use the same 8 KiB field
bound. The full workflow event uses the same 64 KiB envelope bound. The
`bounds.fields` list names each shortened identifier or artifact reference. If
the artifact list must be shortened to fit the envelope, it also names
`payload.artifact_references`.

## Diagnostics

`rho(action="hooks")` returns the loaded files, any untrusted file that was
skipped, the resolved spawn contract for each hook, and recent activity:

```json
{
  "enabled": true,
  "files": ["/home/you/.rho/hooks.toml"],
  "hooks": [
    {
      "status": "active",
      "id": "user:deny-force-push",
      "event": "before_tool_use",
      "tools": "bash, powershell",
      "command": ["/home/you/bin/deny-force-push"],
      "working_directory": "/home/you/.rho",
      "timeout": "2s",
      "environment": ["PATH", "HOME", "…", "RHO_IN_HOOK", "MY_HOOK_TOKEN"]
    }
  ],
  "recent_activity": [
    {
      "hook": "user:deny-force-push",
      "event": "before_tool_use",
      "outcome": "denied",
      "duration_ms": 41,
      "truncated": false,
      "detail": "denied by hook `user:deny-force-push`: force push is not allowed here"
    }
  ]
}
```

Each hook's `status` says whether the session runs it: `active`; `untrusted`
or `off` as above; `pending`, defined by its file but not loaded yet;
`needs_reopen`, defined by its file but of a kind the session started without,
so it loads only once the session is opened again; or `stale`, still run by the
session though its file no longer defines it so.

`/hooks` opens a single-pane overlay with the resolved spawn contract and each
observing hook's latest failure, and reloads the hooks files first. `rho(action="hooks")`
includes all recent activity. Reload is atomic: a blocking decision already in
flight keeps the hook set it started with. A session that started with no
hooks, or without a whole class of hooks (blocking vs observational), needs a
restart to pick new ones up, because installing a gate or worker rebuilds the
runtime.

## Not in this release

Shell command strings, inline script bodies, HTTP handlers, regular-expression
matchers, per-hook model or runtime settings, marketplace IDs, failure-policy
knobs, tool-argument mutation, message injection, and hooks that grant
permissions. Each of those needs its own design.
