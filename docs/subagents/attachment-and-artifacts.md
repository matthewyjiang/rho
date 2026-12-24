---
title: Attachment and artifacts
---

Parent: [Agents and delegation](/subagents).

Observe any delegated run without owning its execution. In the interactive
TUI, `/attach` opens a full-screen picker of subagents from the current
directory, even when none are running. It starts on running runs. Ctrl-R
shows finished transcripts from this directory so you can reopen an old run.
Rows show the agent role, generated title, and current tool or final state.
Enter opens the selected run in place. Escape leaves without attaching.
Clicking a subagent row in the activity rail opens that run directly.

```mermaid
flowchart TD
    attach["/attach or rail click"] --> index[Global run index]
    index --> sessionDir[Session-owned subagents folder]
    index --> globalDir["~/.rho/subagents id"]
    sessionDir --> watch[Read-only event stream]
    globalDir --> watch
    watch --> detach[Detach leaves run running]
```

Runs started by a saved interactive session store durable artifacts with that session:

```text
~/.rho/sessions/<workspace-key>/<created-at>_<session-id>/subagents/<id>/
```

Parentless runs, and runs started by `rho run --no-save`, remain under `~/.rho/subagents/<id>/`. Runs from resumed legacy flat sessions also remain there because those sessions have no folder to own them. Existing global runs are not moved.

Each run directory can contain:

- `result.json` - live status, agent ID, runtime (`rho`, `claude-cli`, `antigravity`, `devin`, or `kiro`; records from older releases may also say `cursor`), provider, model, reasoning level, start/finish timestamps, semantic fingerprint, usage, final result, optional `parent_session_id`, optional `worktree` (`branch`, `path`, and `origin` of the worktree a `worktree: true` run works in), and, for external runtimes, optional `runtime_session_id` and `runtime_model` (the ACP session id and the concrete model the runtime reported; read them according to `runtime`: only `claude-cli` session ids have a resume command). Rho 3 writes these names and still reads the rho 2.x names `claude_session_id` and `claude_model`
- `events.jsonl` - append-only display history used by attachment replay
- `tool-previews.json` - replaceable live tool-argument cards, when arguments stream;
  attach combines these with the journal without retaining every growing snapshot
- `log.txt` - `claude-agent-acp` stderr for `runtime: claude-cli` runs, `agy acp` stderr for `runtime: antigravity` runs

On a slow disk, terminal status can appear before the background writer appends
its terminal display event. If recording cannot keep up, `attachment_error` in
`result.json` reports that the journal is incomplete; the writer still appends
its terminal event when the journal remains writable. Journal errors do not
change the run's success, failure, or cancellation state.

Complete tool starts, execution progress, results, and terminal outcomes remain in
the journal. Live argument previews stay responsive, but exact token-by-token
argument replay is not retained. Orderly interruption saves the latest unfinished
preview once; after an abrupt exit, attach can still read the last live snapshot.
Older journals remain readable without a preview file. Existing logs are not rewritten.
If live preview publication fails, the journal records a notice and continues
retaining durable events and the latest input at its lifecycle boundary.

Run IDs stay globally unique. Opening a listed run first checks the global run index, then scans folder-layout sessions, then checks the legacy global path. The `/attach` picker lists only the runs started in the current directory, so runs from another directory, and older runs the index has no directory for, cannot be opened from the TUI.

Detaching does not cancel execution. The interactive TUI opens this viewer in place and does not own the delegated task. Artifacts remain available for post-run inspection and may contain prompts or workspace content.

Attach uses the interactive session's display settings: `show_reasoning_output`, `zen_mode`, `max_tool_output_lines`, and `theme`. Reasoning and tool events stay in the journal; the view filters them when painting so hide-reasoning and zen match the main session. Click a truncated tool card, or press Ctrl+O, to expand or collapse it.

A direct automation run can persist the same status contract:

```bash
rho run --agent explorer --output-file /tmp/result.json "where is auth handled?"
```

Root session metadata stores the selected agent ID, its fingerprint, and the agent's instructions. Resume fails explicitly when that identity is missing, or when no agent of that ID exists any more. A session resumes with the agent's current definition, its tools, model and runtime included, and with the instructions its conversation was had under. After you edit an agent's instructions, or Rho ships a new text of a built-in such as `lead`, new sessions get the new ones at once and earlier sessions keep theirs until their [next compaction](/configuration/compaction#updated-instructions). A fork, and an earlier point of the session's tree, has the instructions that point ran on. A session saved before Rho stored instructions reads them back from its saved system prompt when the definition changed since. A file of your own that defines that agent's id makes it the agent its sessions resume as.
