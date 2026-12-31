---
title: Codemode
---

Parent: [Tools and workspace](/tools-workspace).

The `codemode` tool lets the model chain other tools in a short
[Starlark](https://github.com/bazelbuild/starlark) script instead of making one
tool call per model turn. Scripts can call native tools such as `read_file`,
`grep`, and `bash`, and tools from connected [MCP servers](/integrations). The
script reduces the results and returns only what the model needs, so large
intermediate output stays out of the context.

`codemode` and its companion `tool_search` are available in every session that
has tools enabled. An agent on Claude Code, Antigravity or Kiro gets them too in
[its daemon session](/daemon#external-agent-sessions), where Rho's file and shell
tools exist only inside scripts and the mode below doesn't apply.

```mermaid
flowchart TD
    Model[Model] --> Codemode[codemode script]
    Model --> Search[tool_search]
    Search --> Schemas[Names and full schemas]
    Codemode --> Nested[Nested tool calls]
    Nested --> Policy[Same permissions, hooks, approvals]
    Policy --> Tools[Native and MCP tools]
```

## Modes

`[codemode] mode` controls which tools the model sees directly. It does not change
what scripts can call.

| Tools | `on` (default) | `only` |
| --- | --- | --- |
| `codemode`, `tool_search` | declared | declared |
| `ui` | declared | declared |
| Native tools | declared | script-only |
| Rarely used built-ins: `workflow`, `rho`, the browser, `link_pull_request`, `unlink_pull_request`, `list_session_pull_requests`, `read_pull_request`, `request_secret`, `mcp_reload`, `get_search_content` | script-only | script-only |
| MCP and OpenAPI tools | script-only | script-only |

- `on`: the model can call native tools directly or through a script.
- `only`: other tools are hidden, so the model reaches them through `codemode`.
  Calling an undeclared tool directly returns an unavailable-tool error.

`unwatch_pull_request` is script-only too in a session that
[can't watch pull requests](/tools-workspace#pull-requests).

The tools list the model sees changes only when the mode, plan mode, or advisor
mode changes. Searching, connecting an MCP server later, or reloading one never
changes it, so the provider's prompt cache, which starts at the tools list,
survives them. The system prompt names the script-only built-ins a session has
under "More tools", except `mcp_reload`, which the `rho-config` skill
describes, and the MCP servers and OpenAPI sources it
connected.

Top-level `tool_search` finds tools that are not declared and **returns each
match's name, description and full argument schema**, which the model then
calls through `codemode`. It changes nothing. It returns 5 matches unless the
call asks for another `limit`. Sessions saved by an earlier Rho may have loaded
tools for direct calls; a resumed one no longer declares them, which costs one
prompt-cache miss.

Both `tool_search` and script `search_tools` rank tools locally with weighted
BM25, without model or network calls. A match in the tool name counts most,
then the description's first paragraph, then the rest of the description and
parameter names, and rarer words count more than common ones such as `get` or
`list`. A query that is exactly a tool's name ranks that tool first. Queries
and tools are compared as lowercase words: `snake_case`, `camelCase`,
`kebab-case`, dotted, and slashed names split into words, and light stemming
lets `creating issues` find `create_issue`. The `mcp__` and `openapi__` name
prefixes count only as low-weight words, so they do not crowd out the tool's
own name; MCP descriptions also start with `MCP server <name>`, so `mcp` or a
server name lists that server's tools.

Script-side `search_tools` and `list_tools` return compact name-and-description
summaries; `describe_tool` returns complete schemas. Use them for broad catalog
browsing, so large inventories stay out of context.

A nested call's images, such as a browser screenshot, reach the model with the
`codemode` result, also when the script fails. What it shows besides text, such
as a browser tab or an MCP image, shows on the `codemode` call in clients. Each
[surface](/tools-workspace#surfaces) a script's `ui` calls show appears as a
`ui` call of its own, and comes back with the session. A script may show up to
4 MiB of surface messages; the `ui` call after that is refused.

Set the mode in [configuration](/configuration#codemode) or with
`/codemode on|only` in the [interactive TUI](/interactive-tui). The command
applies to the next model request and saves the preference. `/codemode status`
(or bare `/codemode`) shows the current mode in the status bar.

## Permissions

Codemode is not a permission level. Each nested call goes through the same
[permission mode](/configuration/permissions), hooks, and approval session as a
direct call. [MCP and OpenAPI tools](/integrations/mcp#what-holds-these-tools)
are held by less than Rho's own. A call that needs approval pauses the script until you allow or deny
it, and approvals you already gave apply to nested calls too. Questions from a
nested tool reach you through the parent `codemode` call. Cancelling the parent
call cancels the nested call that is running.

A script cannot call `codemode` or `tool_search`. Rho rejects either name as an
unknown tool.

## Script API

Scripts use standard Starlark: `def`, `for`, `if`, comprehensions, and f-strings,
with `json` and `sum` added. There is no `while`, `try`, `import`, or exception
handling. To loop until a
condition holds, iterate over `range(N)` and `break`; the cap bounds the loop
like the script's tick and nested-call limits already do:

```python
pid = call_tool("process", {"action": "start", "command": "make test"})["data"]["process_id"]
for _ in range(20):
    polled = call_tool("process", {"action": "poll", "process_id": pid, "wait_seconds": 5})
    if polled["is_error"] or polled["data"] == None:
        break
    if polled["data"]["state"] not in ("running", "starting"):
        break
```

| Function | Returns |
| --- | --- |
| `call_tool(name, args=None)` | One result dictionary |
| `call_tools([(name, args), ...])` | Result dictionaries in input order |
| `search_tools(query, limit=10)` | `[{name, description}]` rows |
| `list_tools(limit=50)` | `[{name, description}]` rows |
| `describe_tool(name)` | Full catalog entry: the `parameters` schema and the `returns` schema of a successful result's `data` (`None` for text-only tools) |
| `print(...)` | Captures a line of output |
| `json.decode(text)` | The value in a JSON text, such as the `content` of a tool that returns JSON as text. Text that is not JSON stops the script |
| `json.encode(value)` | Compact JSON text |
| `sum(iterable, start=0)` | The total, as in Python: `True` counts as 1 |

Pass a tool name and an argument dictionary to `call_tool`, or batch
independent calls with `call_tools`. There is no `tools.<name>` namespace.
Names are the ones `list_tools()` returns, such as `bash`, `read_file`, or the
full `mcp__<server>__<tool>` for an MCP tool. A proxy in front of the model may
declare a built-in tool under a longer name, even one that looks like an MCP
name; scripts still use the `list_tools()` name.
`call_tool`, `call_tools`, and `describe_tool` also accept another harness's
spelling of an MCP tool name, such as T3 Code's `mcp__t3_code__task_status` for
`mcp__t3-code__task_status`, when it names exactly one tool. See
[MCP tool names](/integrations/mcp#discovery-and-tool-calls).

Each result is a native Starlark dictionary with three string keys. Use bracket
indexing, not dot access:

- `"is_error"`: `True` when the call failed, or when its command
  [still runs](/tools-workspace/background-processes#commands-that-take-long):
  `"data"` then has a `"state"` of `"running"` and the `"process_id"`. See
  [Failed calls](#failed-calls).
- `"content"`: the text the model would have seen from a direct call.
- `"data"`: the tool's structured result, or `None` when the tool returns text only
  or the value exceeds the tool output limit. See
  [Structured output](/sdk/tools#structured-output) for built-in result shapes.

`call_tools` runs independent calls concurrently, up to 4 at once. That is the
same limit Rho applies to a parallel tool batch from the model. A script must
make dependent calls in order itself. Results stay in input order, and a failed
call does not stop its siblings.
Check every returned dictionary before using its data, including batch results.
A non-error result can still have `"data": None` for text-only or oversized
results.

Result dictionaries support normal dictionary operations such as `dict()`,
`get`, `update`, and equality. JSON objects in `data` and discovery entries
are also native dictionaries; JSON arrays are lists.

Assign `result = ...` to return a JSON value. On success, the model receives the
printed lines followed by `result`. A value that cannot be represented as JSON
fails the script instead of becoming `null`. Other variable names, such as
`hits` below, are chosen by the script; only `result` is the output convention.

```python
hits = call_tool("grep", {"pattern": "TODO", "path": "src"})
files = []
if not hits["is_error"] and hits["data"] != None:
    files = [entry["path"] for entry in hits["data"]["files"]]
print(f"{len(files)} files with TODOs")
result = files[:20]
```

### Failed calls

A failure the tool itself reports is a value: the script goes on, `"is_error"` is
`True` and `"content"` says what went wrong. That covers a shell command that
exited nonzero, an MCP `isError` response, a missing file, a request that timed
out, a click on an element that is gone, arguments the tool rejects, and an action
the tool itself refuses, such as `sessions` for a workspace outside the session's
scope. A script that ignores `"is_error"` therefore runs to its end, so check it
before a call that depends on the last one. If it also prints and returns
nothing, the model gets the names of the calls that failed and the first error.
It is always told which commands
[still run in the background](/tools-workspace/background-processes#commands-that-take-long).

These stop the script instead:

- a permission denial: a call that a person, the permission mode or a hook
  denied, or that names a file outside the folders the session may use;
- a call that ends in an error after a person declined or dismissed a question
  it asked, such as a `questionnaire` (an MCP server that asked may answer with
  a result of its own, which is a value);
- a name that is no tool, arguments that are not a dictionary, or a tool that
  crashed;
- cancelling the `codemode` call, or going over the nested-call limit;
- an error in the script itself, such as a missing key or `fail()`.

In `call_tools`, the first three are an `"is_error"` result for that call, and
its siblings' results survive.

A script that stops keeps its work: the model gets what it printed, then the
error, and every image its calls returned. A turn that is cancelled or fails
before the model reads them drops them.

## Waiting for a process

Scripts do not receive process-exit notifications. To wait within a script,
check each `process` result dictionary, then read its `"data"` dictionary and
poll with `data["process_id"]` and `cursor: data["next_cursor"]` while
`data["state"]` is `"starting"` or `"running"`.
Use `wait_seconds` to wait for output or completion rather than busy-polling.
If you also need all output, continue polling while `data["output_pending"]` is
true, even after the state becomes terminal.

Oversized structured snapshots return a smaller page of `data["chunks"]` while
keeping their control fields. `data["next_cursor"]` points to the first deferred
chunk; the next poll retrieves it while it remains retained. An optional
`data["output_budget"]` notice reports `max_output_bytes`, the original
`received_bytes`, and counts of `deferred_chunks` and `omitted_chunks`. A chunk
that cannot fit by itself is omitted and its cursor consumed, matching the
process poll budget policy; model-facing text is unchanged by this JSON paging
step. Ordinary retention loss still appears as `data["truncated"]`. If even the
control fields exceed the limit, the existing truncation notice appears in
`content` and `data` is `None`; stop and report that result rather than polling
without a cursor.

## Limits

| Limit | Value |
| --- | --- |
| Nested tool calls per script | 64 |
| Interpreter steps | 100,000 |
| Heap | 8 MiB |
| Call stack depth | 64 frames |
| Nesting of JSON: `json`, call arguments, and `result` | 127 levels |
| Output (prints plus `result`) | Native tool output limit |

A `call_tools` batch counts toward the 64-call limit before any call in it starts.
There is no separate wall-clock limit for scripts; each nested tool keeps its own
timeout. A script that fails retains its captured prints and call log. The
model-facing text shows prints first, then the failure diagnostic. If that
output exceeds the limit, prints are truncated with a notice so the failure
block survives. The structured codemode result includes an `error` string with
the full multi-line Starlark diagnostic on failure; that field is omitted on
success.

## In the TUI

The `codemode` card streams the literal script with syntax highlighting **while
the model generates the script argument**, before the argument JSON closes or
the script executes. This is decoded source, not escaped JSON or nested-call
execution progress. A collapsed generating card follows the newest source rows
within the tool-card display budget; expand it with Ctrl+O to inspect all source
received so far. Earlier rows remain available rather than being discarded.

The card keeps its source shape during execution and after it finishes, when
the header gains the nested-call count. Completed and resumed cards use the
normal collapsed view from the beginning of the script. Sessions saved by older
Rho versions resume without the count.

Scripts use Python-style highlighting. Source lines up to 4 KiB keep their colors
when wrapped across terminal rows. Longer lines remain readable as plain text,
with a notice showing the line size and highlighting budget. Splitting a long
batch across source lines avoids this limit; it does not affect whether the
script can run.
