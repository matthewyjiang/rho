# Devin ACP fixtures

Inputs for the offline Devin daemon-session tests in
`tests/support/daemon_devin_sessions.rs`. A `devin` shim on PATH refuses any
command but `devin acp --cloud`, then execs the debug-only
`rho __acp-fixture-agent`, which plays a script over ACP v2 stdio.

- `session.json`: a Devin Cloud session, one `devin` process per turn. Its
  `session/new` offers no modes and the select options a live
  `devin acp --cloud` 3000.16.16 session offered on a Pro login (2026-12-08):
  `org_id`, `repos`, `persona_slug`, `devin_version` with its 17 values
  (current `devin-2-5`) and `platform` (`linux`, `macos`, `windows`, current
  `linux`). The `devin_version` names and descriptions are the recorded ones
  where the recording kept them (SWE-2.1 and Lite); the others name their id.
  The org and repository values are placeholders. Every turn replies
  `rho-devin-session-reply` and ends `idle` with `end_turn`, asking no
  permission, as the live session did.
