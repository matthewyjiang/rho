---
name: rho-workflow-authoring
description: Write and run durable Starlark Rho workflows (.star). Load only when asked for a Rho workflow.
---

# Author Rho workflows

Use ordinary tools or subagents for ad-hoc multi-step and parallel work. Write a workflow when asked, or when execution needs persisted dependencies and durable resume.

## Layout and workflow-local agents

Keep workflows under `.rho/workflows/` in the workspace:

- Standalone file: `.rho/workflows/<name>.star` (no companion files).
- Folder workflow: `.rho/workflows/<name>/workflow.star` with companion scripts, local `.star` helpers, and workflow-local agents under `<workflow_dir>/agents/<id>.md`.
- Do not create both `<name>.star` and `<name>/workflow.star` for the same name; `/workflow:<name>` refuses to guess.
- Prefer built-in agents (`explorer`, `reviewer`, `worker`, `default`). When a workflow needs a custom role, put `<workflow_dir>/agents/<id>.md` next to `workflow.star` (standard Rho agent format; wins on ID conflicts for that plan only) instead of `~/.rho/agents` or `.agents/agents`.

Starlark runs only during `validate` and `plan`. `run` and `resume` use the frozen graph only. Each node still runs under current permission policy, hooks, and approvals. Inputs are persisted in the plan and shown to users; never pass secrets as inputs.

The `workflow` tool uses normal permissions. Do not ask a separate confirmation questionnaire when the user already asked to run a workflow; ask only for missing inputs or real decisions.

## Complete example

```starlark
def build(inputs):
    inspect = agent(
        name = "inspect",
        agent = "explorer",
        prompt = template([
            "Inspect ",
            inputs["target"],
            " in ",
            inputs["mode"],
            " mode. Return the required JSON value only.",
        ]),
        access = "read_only",
        output = schema.record({
            "decision": schema.enum_(["approve", "revise"]),
            "summary": schema.string(),
            "note": schema.optional(schema.string()),
        }),
        timeout_seconds = 1800,
        max_output_bytes = 12000,
    )

    test = command(
        name = "test",
        argv = ["cargo", "test", "-p", inputs["package"]],
        cwd = ".",
        needs = ["inspect"],
        when = condition.equals(output("inspect", ["decision"]), "approve"),
        timeout_seconds = 1800,
        max_output_bytes = 12000,
        allow_failure = True,
    )

    report = agent(
        name = "report",
        agent = "worker",
        needs = ["inspect", "test"],
        when = condition.not_(condition.equals(status("test"), "skipped")),
        prompt = template([
            "Write the report. Inspection summary: ",
            output("inspect", ["summary"]),
        ]),
        access = "mutating",
        timeout_seconds = 1800,
        max_output_bytes = 12000,
    )

    return workflow(
        name = "review",
        nodes = [inspect, test, report],
        exports = {"summary": output("inspect", ["summary"])},
    )

WORKFLOW = define(
    inputs = {
        "target": input.string(default = "."),
        "package": input.string(),
        "mode": input.enum_(["fast", "full"], default = "fast"),
    },
    build = build,
)
```

## Entry, modules, and values

- Export one `WORKFLOW = define(inputs = {...}, build = build)`. Rho validates inputs first and calls `build` once.
- Return `workflow(name = "...", nodes = [...], exports = {"key": output("node", ["path"])})`. `exports` is optional; use `output("node", [])` to export a whole typed value.
- Load shared `.star` helpers by root label: `load("//.rho/workflows/common.star", "helper")`. Modules must be `.star` files under the module root with no absolute path, `..`, empty segment, platform prefix, symlink, or import cycle.
- Pure Starlark only: no process, filesystem, network, environment, clock, or random API. Accepted values: `None`, `bool`, signed 64-bit `int`, `str`, `list`, and string-keyed `dict` (no floats or sets).

## Inputs

```starlark
input.string(default = "optional")
input.integer(default = 3)
input.bool(default = False)
input.enum_(["fast", "full"], default = "fast")
```

Omit `default` for a required input.

## Nodes

Every node requires a unique portable `name` (1-63 ASCII bytes: `[a-z][a-z0-9_-]*`, same rule for workflow and input names) and positive frozen `timeout_seconds` (max `86400`) and `max_output_bytes` (max `8 MiB` per stream; `64 MiB` total across the graph, with command/shell nodes counting twice for stdout and stderr). Optional on all nodes: `needs = [...]`, `when = ...`, `allow_failure = False`, `output = ...`.

- **`agent(name, agent, prompt, access = "mutating", ...)`**: `prompt` is a string or `template([...])`. Set `access = "read_only"` only for a Rho agent whose frozen tools are all non-mutating; external CLI agents (`claude-cli`, `antigravity`, `devin`, `kiro`) must be `"mutating"`. With an `output` schema, the final answer must be one raw JSON value (no prose or code fences).
- **`command(name, argv, cwd = ".", ...)`**: `argv[0]` must be a static executable string; later elements may be strings or `template([...])` (which can include `output(...)`). Always `mutating`; `cwd` must stay relative under the workspace.
- **`shell(name, executable, arguments, command, cwd = ".", ...)`**: explicit shell invocation (`executable = "bash"`, `arguments = ["-lc"]`, `command = "..."`). All fields are static; never interpolate `output(...)` into shell source. Always `mutating`.
- **Platform limit**: command, shell, and external-CLI agent nodes are rejected at planning outside Linux and Android.

## Schemas, references, and conditions

Output schema constructors (max depth 6):

```starlark
schema.null()
schema.bool()
schema.integer()
schema.string()
schema.enum_(["approve", "revise"])      # scalar members only
schema.list(schema.string())
schema.optional(schema.string())         # record fields only
schema.record({"req": schema.string(), "opt": schema.optional(schema.integer())})
schema.stdout_json(schema.record({"passed": schema.bool()}))  # command/shell outer wrapper only
```

`schema.stdout_json` parses the entire bounded stdout as one JSON value, and only when the command succeeds; use it only for commands that print pure JSON (such as a helper script).

References must point to an ancestor node (via `needs`) and a valid schema path:

```starlark
output("inspect", ["decision"])
status("test")
exit_code("test")   # command/shell nodes only
```

`template([...])` parts must be strings or `output(...)` references (convert integer/bool inputs with `str(...)`).

Conditions (max depth 2: a leaf predicate is depth 1, and wrapping with `all`/`any`/`not_` is depth 2, so do not nest `all`/`any`/`not_` inside each other):

```starlark
condition.equals(output("inspect", ["decision"]), "approve")
condition.is_one_of(status("test"), ["success", "failure"])
condition.equals(exit_code("test"), 0)
condition.all([cond_a, cond_b])
condition.any([cond_a, cond_b])
condition.not_(cond_a)
```

Status values: `success`, `failure`, `denial`, `cancellation`, `skipped`, `blocked`. Exit-code conditions take 32-bit integers (`equals` or `is_one_of`).

## Operate a workflow

- **Model tool:** call `workflow` through `codemode`. Its schema documents actions `validate`, `plan`, `run`, `start`, `status`, `cancel`, and `resume` (with optional `recover_uncertain: true`). Tool `plan_id`/`run_id` require full UUIDs. `run`, `start`, and `resume` run in the background and deliver results automatically; do not poll. Read artifacts with file tools only when needed.
- **CLI:** see `rho workflow --help` (`list`, `validate`, `plan`, `run`, `status`, `cancel`, `resume`; accepts unique UUID prefixes; `--input 'key=json'`). Non-interactive `run` and `resume` need `--yes`. Foreground `run`/`resume` exit 0 on `success` or external `rho workflow cancel`, and exit 1 on `failure`, `denial`, `blocked`, or Ctrl+C/SIGTERM.
- **Recovery (`needs_recovery`):** inspect uncertain attempts with `rho workflow resume <RUN_ID> --dry-run` before confirming with `--recover-uncertain` (or `recover_uncertain: true` in the tool).
- **Slash command:** workflows under `.rho/workflows/` are runnable as `/workflow:<name>`.
- **Docs:** `https://matthewyjiang.github.io/rho/workflows/authoring`.
