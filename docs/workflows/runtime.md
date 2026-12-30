---
title: Workflow runtime
---

Parent: [Workflows](/workflows).

Run state, scheduling, workspace access, digests, permissions, cancellation, artifacts, and limits.

## State and outcome

Nodes move through a small set of typed states. Terminal outcomes stay distinct
so conditions and resume logic never treat them as interchangeable.

```mermaid
stateDiagram
    [*] --> pending
    pending --> ready: deps and when ok
    pending --> skipped: when is false
    pending --> blocked: required value unavailable
    ready --> running: scheduler launches
    running --> success
    running --> failure
    running --> denial
    running --> cancellation
```

### Node states

- `pending`
- `ready`
- `running`
- `success`
- `failure`
- `denial`
- `cancellation`
- `skipped`
- `blocked`

`skipped` means a condition evaluated false. `blocked` means the node cannot
run because a required input or dependency result is unavailable. These states
are not interchangeable.

### Workflow outcomes

Workflow outcomes are `success`, `failure`, `denial`, `cancellation`, or
`blocked`. `allow_failure = True` affects workflow outcome only. It does not
turn a failed node into success, and status conditions still see `failure`.

## Deterministic scheduling

The scheduler uses only the frozen program, durable state, and frozen capacity
settings. It does not use wall-clock timing to choose a ready node.

```mermaid
flowchart TD
    pass[Scheduling pass] --> update[Update deps and conditions in node ID order]
    update --> ready[Build ready set in node ID order]
    ready --> pick[Launch first node that fits capacity]
    pick --> more{Another node fits?}
    more -->|yes| pick
    more -->|no| wait[Stop until state changes]
```

For each scheduling pass, Rho:

1. updates dependency and condition states in node ID order
2. builds the ready set in node ID order
3. launches the first node that fits total, agent, command, and checkout limits
4. repeats until no more node fits

Completion order can vary when nodes run in parallel. The next launch decision
for a given durable state does not.

## Workspace access

Rho uses one canonical checkout. It does not create or merge worktrees.

```mermaid
flowchart LR
    readers[Read-only nodes] -->|share| checkout[Canonical checkout]
    writer[Mutating node] -->|exclusive| checkout
```

### Access rules

- A Rho agent may use `read_only` only when its frozen capability set excludes
  writes, process execution, nested agents, nested workflows, and other
  mutating tools.
- A `claude-cli` node is always mutating in the first release.
- Direct and shell command nodes are always mutating.
- Read-only nodes may run together.
- A mutating node needs exclusive checkout access.

An in-process fair lock prevents a stream of readers from starving a writer.
Separate Rho processes use a shared filesystem lock. Cross-process lock order
is safe but not fair, so a mutating node can wait behind readers from other Rho
processes.

## Plans, digests, and exact resume

A plan records:

- normalized program, root parameter schemas, and bound inputs
- source labels, sizes, and content digests
- resolved agent setup and capability sets
- resolved command, script-interpreter, and working-directory identities
- working directories and environment policy
- timeout and output limits
- schemas and scheduler settings
- planner format identity

Rho calculates `program_digest` from a versioned canonical binary encoding,
not from pretty JSON. The frozen program contains its name and one root scope
with parameter schemas, typed named exports, and static nodes. JSON remains available for inspection.
This release does not execute map or iterate controllers or create nodes at
runtime.

Resume checks the copied program and schema version. It uses current trust and
security policy only to narrow authority. It cannot widen the frozen plan. If a
plan needs project trust that has since been removed, create a new plan after
you resolve trust. Resume does not read the plan or any workflow source file.

Before execution, Rho opens each frozen executable, script interpreter, and
working directory with no-follow checks and compares its content and file
identity with the confirmed program. Linux and Android launch the executable,
script interpreter, and working directory through those verified handles, so a
path replacement after the check cannot select another object. Frozen workflow
command execution fails closed on other targets, such as macOS and Windows.
Those targets do not use the verified original path because their current
process adapter cannot keep the same handle-based guarantee. There,
`workflow validate`, `plan`, and `start` reject a workflow with a command node
or an external CLI agent node (Claude CLI or Antigravity) before you
approve it, with the same error a launch would give. Workflows with only
in-process Rho agent nodes remain available there.

## Permissions, approval, and trust

Starting a frozen plan and approving its capabilities are separate. The CLI
uses an explicit plan confirmation (or `--yes`). In chat, selecting Start or
authorizing the model's `workflow` tool invocation starts the plan without a
second questionnaire. Each run still records its exact frozen program digest.

Starting a plan:

- names the exact program digest
- applies to one new run
- does not create a session-wide allow rule
- does not change permission mode
- does not trust project files
- does not bypass hooks
- does not authorize any child node capability

Every command node uses the host-only `workflow_command` tool with the frozen
process facts. The request follows this order:

```mermaid
flowchart TD
    policy[workspace policy] --> before[before_tool_use hook]
    before --> approval[host approval when policy requires it]
    approval --> exec[execution]
    exec --> after[after_tool_use hook]
```

Permission modes map a `workflow_command` process request as follows:

| Permission mode | Policy decision | Host prompt |
| --- | --- | --- |
| `bypass` | allow | no |
| `auto` | allow tracked workspace edits; require approval (classifier) for other writes and process | classifier, then human after three consecutive or twenty total denials when a responder is available |
| `allow_edits` | allow tracked workspace edits; require approval for other writes and process | yes, when a responder is available |
| `plan` | deny | no |
| `supervised` | require approval | yes, when a responder is available |

The `before_tool_use` hook still runs when policy returns allow. A host prompt
runs only for `require approval`. Headless `supervised` and `allow_edits` runs
fail closed when no approval responder is available.

Project workflow sources and project agent definitions follow project trust
rules. User hooks remain eligible. Project hooks stay inactive until the
workspace is trusted. See [Hooks](/hooks).

## Cancellation and process exit

Cancellation is durable intent. The active owner walks a fixed cleanup path
before it stores terminal state.

```mermaid
flowchart TD
    req[Cancel request] --> stopNew[Stop new launches]
    stopNew --> intent[Record cancellation intent]
    intent --> stopActive[Cancel active agents and process trees]
    stopActive --> cleanup[Bounded cleanup]
    cleanup --> store[Store attempt and node outcomes]
    store --> unlock[Release checkout and run locks]
    unlock --> final[Write final durable state]
```

The active owner:

1. stops new launches
2. records cancellation intent
3. cancels active agents and command process trees
4. waits for bounded cleanup
5. stores attempt and node outcomes
6. releases checkout and run locks
7. writes a final durable state

Rho does not mark an active process cancelled before the owner has stopped it.
On a clean application exit, Rho uses the same path. This includes a daemon
stop or restart. A cancelled run is listed as `completed` with outcome
`cancellation`. Use `resume` to continue it.

After an unclean exit, an attempt with uncertain process ownership becomes
`needs_recovery`. Rho does not infer success and does not start an automatic
retry. When the daemon starts, it checks the workflow jobs its predecessor
left running. Inspect the processes and artifacts and make sure no step is
still running before passing `--recover-uncertain` or using `recover_uncertain: true`
with the workflow tool. The [starting agent hears once](/daemon#lost-processes)
about a workflow the daemon interrupted.

A Rho agent attempt runs in a saved session that session lists leave out,
whose id its `status.json` records before the agent starts. The session saves
before each model request and before each batch of tool calls. On confirmed
recovery, an attempt with a recorded session reopens it and continues under the
same attempt number; if its prompt was not saved yet, it sends the prompt. A
session that already holds the agent's final reply finishes the attempt with
that reply without another model request. The session must be in the run's
workspace and belong to the agent the plan froze; a session that cannot be
reopened, or that belongs to another agent, fails the attempt. Other uncertain
attempts reset and start a new attempt in a new session. A continued attempt's
timeout starts again from zero.
`resume --dry-run` reports the decision for each attempt, including the session
a continued attempt reopens, without changing the run.

## Artifacts and storage

Workflow data lives below the Rho data directory:

```text
~/.rho/workflows/
  checkout-locks/<WORKSPACE_KEY>.lock
  plans/<PLAN_ID>/
    manifest.json
    graph.json
    sources/<SOURCE_DIGEST>.star
  runs/<RUN_ID>/
    manifest.json
    graph.json
    state.json
    events.jsonl
    mutation.lock
    nodes/<TASK_INSTANCE_ID>/attempts/<ATTEMPT>/...
```

`RHO_HOME` replaces `~/.rho` when set. Rho uses private directories, rejects
symlink store entries, writes state atomically, and appends journal records with
monotonic sequence numbers.

The `graph.json` filename is retained, but its frozen document contains
`program` and `program_digest`. Plan and status JSON serialize these stored
records directly. Task states, outputs, command exits, and completions live in
each scope under `state.scopes`, not in flat root maps.

Plans and runs saved by Rho before 2.15 use version 1 manifests. This release
does not read them. `list` reports them as warnings, and the workflow hub lists
them as unsupported rows read from the manifest alone. Status, run, resume, and
cancel fail with an error that names the record and points at Rho 2.x, which can
still inspect them. Delete in the hub removes them once no process holds the
run's writer lock. Rho does not migrate them.

Source node names are definition IDs. Runtime events, status rows, selection,
progress, hooks, and artifact paths use task instance IDs of the form
`s<scope>.<definition>`, including the root scope (`s0.review`). CLI JSONL
output is wire version `2`. Run journals written before root tasks were
qualified name them by bare definition; Rho still reads those as root tasks.
Attempts remain local to that task instance. State stores task states, outputs,
command exits, completions, and durable attempt records inside their owning
scope, not in global node maps.

Scope closure is journaled separately from task completion. A closed root stores
its outcome and resolved named exports in `scopes.s0.result`; a run completes
only after the root closes. Resume journals reopening before changing tasks in
a closed scope and clears its previous result. CLI JSON status includes this
state; text status prints scope results. Model status and completion notices
include exported values within their existing output budgets. Read artifact
references separately when a bounded summary omits detail.

Plans and runs remain until you remove the Rho data. The first release has no
automatic retention policy. Treat source snapshots, inputs, prompts, model
answers, and command output as sensitive local data.

## Model tool

An agent with the `workflow` capability uses the same service and store as the CLI:

```json
{"action":"validate","file":".rho/workflows/review.star","inputs":{"target":"src"}}
{"action":"plan","file":".rho/workflows/review.star","inputs":{"target":"src"}}
{"action":"run","plan_id":"..."}
{"action":"start","file":".rho/workflows/review.star","inputs":{"target":"src"}}
{"action":"status","run_id":"..."}
{"action":"cancel","run_id":"..."}
{"action":"resume","run_id":"..."}
```

`start` plans a file and runs it in one call. It removes its launch-only plan once the run owns the frozen graph; `/workflow:<name>` uses it. `run`, `start`, and `resume` start in the background and return a run id. Completions arrive at the next turn boundary. Use `status` after delivery, and `cancel` to stop. Do not poll.

A run the tool starts or resumes in a [daemon](/daemon#environment) session takes that session's environment as it is when the run starts or resumes, and keeps it: hooks, command nodes, and agent nodes all run in it, and later prompts do not change it. Planning freezes command executables, their `#!/usr/bin/env` interpreters, and CLI agent binaries as found on that environment's `PATH`, and each node verifies them on the same `PATH` before it starts. `rho workflow` runs use the terminal's environment. Rho never saves the environment with a run, so a run resumed elsewhere takes the resuming session's or terminal's; if its `PATH` finds a different interpreter for a frozen script, the run fails closed with a `frozen filesystem identity drift` error.

Validate and plan authorize the config path, agent catalog, source and loaded modules, planner process facts, command working directories, executable paths, and script interpreters. Paths found during discovery use normal dynamic authorization before Rho reads them. Run and resume use normal tool permissions, without a separate plan-confirmation questionnaire. Node capabilities are authorized separately; removing the extra form does not bypass policy, hooks, or required approvals. Background execution still fails closed when a required approval has no responder. Plan and run tool summaries report `program_digest`.

Cancel returns the same `request_id` and `cancellation_state` as the CLI.

Results are line-oriented summaries under the configured output byte limit. They include diagnostics, IDs, state, and artifact references. They do not return full source or logs. Run, status, and resume return the same summary. A run lifecycle reads as `running`, `completed`, or `needs_recovery`. A node terminal state reads as `success` or `skipped`. An artifact line names the artifact, path, retained bytes, and digest, plus a shortfall note when the retained bytes are not the whole artifact.

A summary over the byte limit keeps whole lines that fit and ends with a notice of dropped lines and sizes. A single line too long to fit is clipped, not dropped.

`workflow_command` is a host-only built-in. The runtime uses it to send one frozen command through normal policy and hooks. Rho never puts `workflow_command` in a model tool list.

## Planning limits

Planning checks named budgets. A limit error names the budget, accepted
limit, and requested or measured value. Runtime values do not use hidden
defaults for timeout or output limits. Rho evaluates untrusted Starlark only in
its supervised planning worker.

### What planning checks

- total source bytes, module count, and module depth
- evaluator work, heap, call stack, and wall time
- string, list, and dictionary sizes
- input depth and bytes
- node and edge count
- condition and schema depth
- schema and serialized program bytes
- rendered templates, expanded prompts and argv, node timeouts, and retained
  command output

The policy location and cancellation acceptance test are described in [Development](/development#workflow-limits-and-cancellation-tests).

## First-release limits

The first release does not support:

- runtime graph creation, graph cycles, or runtime loops
- automatic retry
- automatic worktree creation or merge
- detached daemon runs or remote workers
- conditions based on assistant prose or stdout text search
- arbitrary JSON Schema
- secret workflow inputs
- read-only command nodes
- runtime selection of executable, shell mode, working directory, environment,
  timeout, output bound, agent ID, or access mode
- recovery of uncertain attempts without `--recover-uncertain`
- hooks that schedule nodes, rewrite plans, grant authority, or provide workflow
  data

For a guided authoring reference, load the built-in
`rho-workflow-authoring` skill.
