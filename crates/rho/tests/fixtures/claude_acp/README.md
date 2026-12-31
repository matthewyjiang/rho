# Claude Code ACP E2E fixtures

Inputs for the offline Claude runtime PTY scenarios in `tests/tui_pty.rs`. A
`claude-agent-acp` shim on PATH records argv and cwd, then execs the
debug-only `rho __acp-fixture-agent`, which plays a script over ACP stdio. The
shim answers `--cli auth status` and `--cli --version` itself (see
`tests/support/claude_e2e.rs`).

- `claude-planner.md`: agent pinned to `claude-opus-demo` with tools `Read`,
  `Edit`, and `Bash(git *)`, replacing the system prompt.
- `success.json`: advertises claude-agent-acp 0.100.0's modes and steering.
  One turn: a `Read` call and its result, a `usage_update` with the resolved
  model (`claude-sonnet-5`) and a rate-limit event under `_meta`, the final
  text split as `r` + `ho-claude-e2e-ok`, a `usage_update` with the session
  cost (`0.034271` USD), then `end_turn`. Shapes follow live claude-agent-acp
  0.100.0 recordings (2026-11-04). The delegated runs and the advisor both
  play it.
- `error.json`: partial text, then `max_turn_requests`.
- `session_asks.json`: a daemon session on Claude Code that a person attends
  (`tests/support/daemon_acp_sessions.rs`), one `claude-agent-acp` process per turn,
  advertising `sessionCapabilities.resume`. The first process asks to run
  `touch go` (kind `execute`, with claude-agent-acp's `allow_once`,
  `allow_always`, and `reject_once` options), then sends an `AskUserQuestion`
  form (`elicitation/create`, one titled single select and its free-text
  companion, as claude-agent-acp 0.114.0 sends it), then replies
  `rho-claude-asks-first`. Each process that resumes the session asks to run
  `touch go` again and replies `rho-claude-asks-resumed`.
- `session_replies.json`: that session's agent replying
  `rho-claude-replies-first` in its first process and
  `rho-claude-replies-resumed` in each process that resumes it, asking
  nothing.
- `session_tools.json`: a daemon session on Claude Code that takes MCP
  servers over its connection (`mcpCapabilities.acp`), as claude-agent-acp
  does, and discovers and lists rho's server while it sets the session up.
  Its one turn calls the served `questionnaire`
  (one `color` choice, tool call `toolu_rho_ask`) and then the served
  `process` to start `cat gate > served-go` (tool call `toolu_rho_run`,
  which blocks on a FIFO the test writes once the turn ended), and replies
  `rho-claude-tools-done`.
- `session_tools_plan.json`: `session_tools.json`'s setup, for a session a
  person opened in Plan. Its one turn lists rho's `bash`, `read_file` and
  `workflow`, those a `codemode` script finds, before and after it asks to
  leave plan mode (tool call
  `toolu_plan`, kind `switch_mode`, plan `Run the command`, with
  `allow_once` and `reject_once` options), then calls the served `process`
  to start `cat gate > served-planned` (tool call `toolu_rho_run`, gated as
  in `session_tools.json`), and replies `rho-claude-planned-done`.
- `session_tools_script.json`: `session_tools.json`'s setup. Its one turn
  calls the served `codemode` (tool call `toolu_rho_script`), whose script
  runs `touch denied` and then `touch ran` with rho's `bash`, asks one `color`
  question, waits on a `ui` surface `merge`, and returns whether each command
  and the `ui` call failed, and the answer. It then
  calls `bash` directly, which it is not declared, and replies
  `rho-claude-script-done`.
- `session_tools_mcp.json`: `session_tools.json`'s setup. Its one turn
  calls the served `codemode` (tool call `toolu_rho_mcp`), whose script
  returns what the `search` tool of the user's MCP server `probe` answers,
  and replies `rho-claude-mcp-done`.
- `session_tools_ui.json`: `session_tools.json`'s setup. Its one turn
  announces a call of the served `ui` (tool call `toolu_rho_ui`, titled
  `mcp__rho__ui`, kind `other`, named in `_meta.claudeCode.toolName` as
  claude-agent-acp names an MCP tool), calls it to show a `Merge` button on
  surface `merge` and wait for the person's action, ends its own card of
  the call `completed` once the call returned, then announces and calls the
  served `tool_search` (tool call `toolu_rho_search`, titled and named
  `mcp__rho__tool_search`), a call that returns at once, and ends its own card of it
  `completed`, with the text `the agent's own result`, as the next message
  after the call's reply. Last, it calls `ui` for the Express notation
  (`notation: true`, tool call `toolu_rho_notation`). It replies
  `rho-claude-ui-done`.
- `session_tools_agent.json`: `session_tools.json`'s setup. Its one turn
  announces a call of the served `agent` (tool call `toolu_rho_agent`,
  titled and named `mcp__rho__agent`), calls it to start the built-in
  `default` agent with a prompt the fake model plays as a `bash` call of
  `cat gate` (a FIFO the test writes once the turn ended, so the subagent
  outlives the turn), ends its own card of the call `completed` with the
  text `the agent's own result`, and replies `rho-claude-agent-done`.
- `session_tools_background.json`: `session_tools.json`'s setup, advertising
  steering and `sessionCapabilities.resume`. Its first process's turn says
  `starting the work`, calls the served `process` to start `true` (tool call
  `toolu_rho_quick`) and then `cat gate` (tool call `toolu_rho_gated`, which
  blocks on a FIFO the test writes once the turn ended), waits for a
  `_session/steering` request (the quick task's exit), and replies
  `rho-claude-background-steered`. Each process that resumes the session
  replies `rho-claude-background-resumed`, asking nothing.
- `session_tools_follow_up.json`: `session_tools.json`'s setup, advertising
  steering but declining every steer with `promptRequired`. Its first turn
  calls the served `process` to start `true` (tool call `toolu_rho_quick`),
  says `rho-claude-follow-up-first`, waits for a `_session/steering` request
  (the task's exit, which it declines), and ends; the run then sends the
  exit as a follow-up turn, which replies `rho-claude-follow-up-heard`.
- `session_tools_wake.json`: `session_tools.json`'s setup, advertising
  steering and `sessionCapabilities.resume`. Its first process's turn calls
  the served `process` to start `cat gate` (tool call `toolu_rho_gated`,
  which blocks on a FIFO the test writes once the turn ended) and replies
  `rho-claude-wake-started`. Each process that resumes the session replies
  `rho-claude-wake-heard`, asking nothing: the turn the daemon starts on
  its own to deliver the task's exit, for a session opened with
  `idle_wake: turn`.
- `session_tools_wake_refused.json`: `session_tools_wake.json`, except that
  the first process to resume the session has `session/resume` refused
  (marker file `resume-refused`), and a process that resumes it replies
  `rho-claude-wake-retried`.
- `session_tools_lend.json`: `session_tools.json`'s setup, for a session
  another session started (`tests/support/daemon_acp_budget.rs`). Its one
  turn starts a `Task` of its own (tool call `toolu_task`), calls the
  served `sessions` to start a session in its working directory (`$cwd`)
  with the prompt `Report back.` (tool call `toolu_rho_start`), completes
  the `Task`, then calls `sessions` `wait` on the session that call
  returned (`$reply:/session`, tool call `toolu_rho_wait`), and replies
  `rho-claude-lend-done`.
- `session_restart_unsent.json`: a daemon session on Claude Code that takes
  MCP servers over its connection and advertises
  `sessionCapabilities.resume`. Its first process replies
  `rho-claude-restart-first`. The first process to resume the session makes
  `resume-stalled` in its working directory and never answers
  `session/resume`, as an agent that hangs before it takes its prompt does;
  every later one replies `rho-claude-restart-resumed`.
- `session_restart_sent.json`: `session_restart_unsent.json`'s replies, with
  no stall on `session/resume`: the first resumed process to take a prompt
  makes `prompt-held` in its working directory and hangs in that turn until
  cancelled; every later one replies `rho-claude-restart-resumed`.
- `session_v2_steer.json`: a daemon session on Claude Code whose agent
  speaks ACP v2 only, as claude-agent-acp 0.114.0 does, offering its `mode`
  option (`default`, `plan`, `bypassPermissions`) and image prompts. Its one
  turn reports `running`, says `rho-claude-v2-working`, waits for a steering
  `session/prompt`, says `rho-claude-v2-steered`, and goes `idle`.
- `session_v2_plan.json`: `session_v2_steer.json`'s agent, without images,
  for a session a person opened in Plan. Its one turn asks to leave plan mode
  (tool call `toolu_plan`, kind `switch_mode`, plan `Run the command`), then
  to run `touch go` (tool call `toolu_bash`), says `rho-claude-v2-planned`,
  and goes `idle`.
- `session_v2_answers.json`: `session_v2_steer.json`'s agent, without
  images, whose one turn says `rho-claude-v2-reply` and goes `idle`.
- `session_v2_asks.json`: `session_v2_answers.json`'s agent, whose one turn
  asks to run `touch first` and `touch second` at once, neither announced as
  a tool call before, then says `rho-claude-v2-asked` once both are answered,
  and goes `idle`.
- `session_v2_tools.json`: `session_v2_answers.json`'s agent, which takes MCP
  servers over its connection. Its first turn discovers and lists rho's
  server, calls the served `questionnaire` and then the served `process` to
  start `cat gate`, as `session_tools.json` does, says
  `rho-claude-v2-tools-started` and goes `idle`. Its next one, on the
  process's result, says `rho-claude-v2-tools-heard`.
- `session_v2_compacts.json`: `session_v2_answers.json`'s agent, whose one
  turn says `rho-claude-v2-before`, compacts its conversation as
  claude-agent-acp 0.114.0 reports it, `completed` twice, waits for a
  steering `session/prompt`, says `rho-claude-v2-after`, and goes `idle`.
- `session_v2_subagent.json`: `session_v2_steer.json`'s agent, whose one
  turn starts a subagent as claude-agent-acp 0.114.0 does for its Task tool:
  it announces child `child-1` (`Reply pong`, `general-purpose`) on the
  root, hands it its task, `child-1` starts its own subagent `child-2`
  (`Reply ping`) as the adapter does, announcing and tasking it on
  `child-1`'s session, `child-2` says `ping` and goes `idle`, `child-1` says
  `pong` and goes `idle`, the root gets the reply back, says
  `rho-claude-v2-child-said-pong`, and goes `idle`.
- `session_commands.json`: `session_replies.json`'s agent, which names its
  slash commands as claude-agent-acp 0.114.0 does (`available_commands_update`,
  here before `session/new` is answered, as local Devin sends it), then one
  more, `context`, in its first turn. A process that resumes the session names
  none. It replies `rho-claude-commands-first` and
  `rho-claude-commands-resumed`.
- `session_commands_held.json`: `session_commands.json`'s agent, which names
  all four and `code-review`, with a long argument hint, before `session/new`
  is answered; the first resumed process to take
  a prompt makes `prompt-held` and hangs in that turn.
- `session_commands_unsent.json`: `session_commands.json`'s agent, whose first
  resumed process makes `resume-stalled` and never answers `session/resume`.
- `session_v2_commands.json`: `session_v2_answers.json`'s agent, whose
  `session/new` answer names the commands, and whose turn names one more, as
  claude-agent-acp 0.114.0 does on v2.
