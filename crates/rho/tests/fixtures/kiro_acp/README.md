# Kiro ACP fixtures

Inputs for the offline Kiro daemon-session tests in
`tests/support/daemon_kiro_sessions.rs`. A `kiro-cli` shim on PATH execs the
debug-only `rho __acp-fixture-agent`, whose Kiro side
(`crates/rho/internal/rho-other-agents/src/acp_runtime/scripted_agent/kiro.rs`) answers setup and steering and plays
the script's turns.

**Nothing here was recorded by rho, and no part of it has run against real
Kiro.** The message shapes were written by hand from:

- Kiro's documentation: <https://kiro.dev/docs/cli/v3/acp-migration/>,
  <https://kiro.dev/docs/cli/chat/permissions/> and
  <https://kiro.dev/docs/cli/custom-agents/configuration-reference/>.
- The recordings two other ACP clients of Kiro publish, both of
  `kiro-cli acp --agent-engine v3` or its engine: Kiro Crew (Apache-2.0;
  `test/fixtures/acp_frames/kas`) and cyril
  (`experiments/conductor-spike`), of kiro-cli 2.31 to 3.13.

What each of them showed:

- Setup: `_kiro/terminal/shell_type` is asked, and `_kiro/tools/didChange`
  told, before `session/new` is answered. The `model` option can come only in
  a later `config_option_update`, and `effortLevel` only on a model other than
  `auto` (cyril, 2.32.0 and 3.12.0).
- A session mode Kiro does not know: `_kiro/customAgent/not_found`, the mode
  `vibe`, and success (cyril, 2.31.1).
- Permission asks: options `accept`, `always-accept`, `reject` and
  `always-reject`, with the tool, its `consent` and an MCP tool's identity in
  the ask's own `_meta.kiro` (Kiro Crew, 2.32.0; cyril, 3.1.0).
- Steering: `_session/steer` answered `{queued, messageId}`, then
  `steering_injected` or `steering_cleared` (Kiro Crew, 2.32.0).

`session.json` is one conversation: a turn that reads a file, asks to write
one, asks to run a command and asks for a review of the written file, then a
turn in the process that loaded the session, which opens with an update marked
as replayed (`_meta.kiro.replay`; cyril, 3.1.0).
