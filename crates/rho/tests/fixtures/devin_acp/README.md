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
  The org and repository values are placeholders. `repos` pages as a
  zero-prompt `session/new` on devin 3000.17.16 showed (2026-12-10): no
  `""` value, each value `owner/name` named by its bare name, a page whose
  `_meta` says `cognition.ai/hasNext` and gives the `cognition.ai/after`
  cursor, and a `session/set_config_option` to the current value with that
  cursor in its `_meta` answering with the next page (`config_pages`).
  `owner/name`, the repository a test workspace's `origin` names, is on
  page 2, as the live session's own repositories were. Every turn replies
  `rho-devin-session-reply` and ends `idle` with `end_turn`, asking no
  permission, as the live session did. Its `session/new` answer names one slash
  command, `ask`, which local `devin acp` names; whether a cloud session names
  any is unrecorded.
