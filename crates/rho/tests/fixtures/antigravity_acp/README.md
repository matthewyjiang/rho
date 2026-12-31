# Antigravity ACP E2E fixtures

Inputs for the offline `fake_antigravity_acp_runtime_end_to_end` PTY scenario
in `tests/tui_pty.rs`. An `agy` shim on PATH records argv and cwd, then execs
the debug-only `rho __acp-fixture-agent`, which plays `success.json` over ACP
stdio.

- `antigravity-worker.md`: agent pinned to `gemini-3.8-flash` with tools
  `read_file` and `run_command`.
- `success.json`: advertises agy 1.5.0's modes (`default | accept-edits |
  plan`) and its `model` and `thought_level` select options (current model
  `gemini-4-argon`). One turn: a `run_command` call and its permission request
  (kind `execute`; expect `allow` in Bypass), the command result, final text
  `rho-antigravity-acp-e2e-ok`, then `end_turn`. Request shapes and option ids
  follow live `agy acp` 1.5.0 recordings (2026-11-04).
- `session.json`: a daemon session the agent runs turn by turn, one `agy`
  process per turn. It advertises `sessionCapabilities.resume`. A process that
  opens with `session/new` replies `rho-antigravity-session-first`; one that
  resumes `scripted-session` replies `rho-antigravity-session-resumed`.
- `session_load.json`: `session.json` for an agent that advertises
  `loadSession` instead of `sessionCapabilities.resume`: it answers
  `session/load` after replaying a prompt, a tool call, the first reply and an
  old mode, then replies as a resumed process does.
- `session_no_images.json`: `session.json` with `image_prompts: false`, so
  its `initialize` advertises no images, as an adapter that takes none.
- `session_steer.json`: `session.json`, whose first process waits mid-turn
  for a second `session/prompt`, as agy 1.6.7 takes one: it answers the first
  with `end_turn` at once, goes on, and answers the second at the turn's end.
- `session_hang.json`: the same session, whose every turn waits for
  `session/cancel`.
- `session_unresumable.json`: `session.json` without `resumed_turns`, so it
  advertises neither `sessionCapabilities.resume` nor `loadSession`, and a
  later turn cannot reopen the session.
- `session_tools.json`: a daemon session that serves agy rho's tools over the
  stdio bridge. As agy 1.5.21 (ACP server 1.5.21) does, the agent starts the
  stdio server `session/new` declares (`rho __session-tools`), discovers and
  lists its tools in MCP 2026-07-28 before answering, then in its turn
  announces a call of `mcp_rho_questionnaire` (kind `other`, with `name` and
  no tool call id in the MCP call), asks permission for it, calls
  `questionnaire` over stdio, calls `ui` for the two parts of the Express
  notation (`notation: true`, then with `part: 2`), and replies
  `rho-antigravity-tools-done`.
- `session_child_tools.json`: a run the `agent` tool starts, served rho's
  tools as in `session_tools.json`: its first turn asks with a
  `questionnaire` and starts a `process`, whose result its second turn
  answers.
- `session_subagents.json`: `session_tools.json`'s setup, whose turn lists
  what its scripts may call and starts an `explorer`. The subagent's own
  process plays it too, and is refused the `agent` call.
- `session_tools_todo.json`: `session_tools.json`'s setup, whose first process
  calls the served `todo` to set two items (`Read` in progress, `Write`
  pending) and replies `rho-antigravity-todo-first`. A process that resumes the
  session completes `Read` from a `codemode` script and replies
  `rho-antigravity-todo-resumed`.
