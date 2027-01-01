---
title: Sessions
---

Rho persists interactive conversation history so you can resume work later.

```mermaid
flowchart TD
    first[First user message] --> folder[Session folder under workspace key]
    folder --> transcript[session.jsonl tree]
    folder --> web[web sidecar]
    folder --> kids[subagents artifacts]
    transcript --> resume[rho --resume /resume]
    transcript --> tree["/tree branch restore"]
```

## Storage location

Sessions persist automatically under:

```text
~/.rho/sessions/<workspace-key>/
```

`<workspace-key>` contains a readable encoding of the absolute working directory plus a stable hash to avoid path collisions. Rho uses the current directory as its [workspace](/tools-workspace). Sessions started through [`rho acp`](/integrations/acp) use this same tree and show up in `rho sessions list` and `rho -R`. [`rho run`](/automation-cli#sessions-commands-and-questions), Rho subagents, and workflow agent nodes save their sessions here too. Session lists, pickers, `-c`, and ACP session lists hide them. Commands that take a session id, such as `rho sessions export <ID>` and `rho --resume <ID>`, still open them.

### Layout

New sessions use one folder per session:

```text
~/.rho/sessions/<workspace-key>/<created-at>_<session-id>/
  session.jsonl    # append-only transcript
  web/             # pages, search results and GitHub clones
  subagents/       # delegated run artifacts owned by this session
  recall/          # originals of tool results elided by compaction
  seen-files.jsonl # which version of each file the agent last saw
```

The transcript keeps the diff of each file change and how many tools each `codemode` script called, so the TUI shows a resumed session's tool cards as they were. It also keeps the [surfaces](/tools-workspace#surfaces) a script showed, so they come back with the session. They are never sent to a model. So a session file can hold file contents from edits, including a secret, also when workspace rewind is off; exports leave the diffs and those surfaces out. A one-line value given through [`request_secret`](/tools-workspace#secrets) is masked. Older Rho versions open these sessions without them and leave them in the file.

Rho still opens legacy flat transcripts directly:

```text
~/.rho/sessions/<workspace-key>/<created-at>_<session-id>.jsonl
```

For those legacy files, web tools use a sibling companion directory named `<created-at>_<session-id>.web/` when needed. Session discovery accepts either the folder transcript path or the legacy `.jsonl` file path.

Deleting a session removes its `web/` folder. It leaves [web content](/tools-workspace/web-access#storage) that older versions saved in `~/.rho/web-access/` in place, so earlier `responseId` values still work.

`~/.rho/sessions/index.sqlite3` is the session catalog behind listing, resume-by-id, and titles. It is an owner-only SQLite cache in WAL mode, so `index.sqlite3-wal` and `index.sqlite3-shm` appear beside it while Rho runs. Rho compares the catalog rows with the size and modification time of each transcript, so rows that lose their latest writes (for example, after a power loss) repair themselves. `rho sessions list`, `rho --resume`, `rho -c` and deletes do this first. The daemon's lists and searches do not wait for it: Rho UI's, and the lists `/resume`, `/sessions` and `Ctrl+T` open. The daemon compares them when it starts and then behind its lists and searches, at most once a minute, and less often on a slow disk, where it can take over an hour. Until then such a list or search can miss a session, or show an older state of it. Session titles live only in the catalog and are written durably, and so do the [marks](/protocol#session-marks) daemon clients such as Rho UI set on sessions (done, snoozed, pinned). To rebuild the catalog, stop every Rho process, then delete `index.sqlite3`, `index.sqlite3-wal`, and `index.sqlite3-shm` together; this drops titles and marks. Copy or move the three files together too, never `index.sqlite3` alone. If `index.sqlite3` is a symlink, SQLite keeps the `-wal` and `-shm` files beside its target instead. Like Rho's other SQLite stores, WAL requires `~/.rho` on a local filesystem, not a network home directory shared by several machines.

## Creating a session

Starting `rho` opens the [interactive TUI](/interactive-tui). Rho creates a new session folder only after you send the first message.

### Sessions without saving

For a throwaway conversation, start Rho with:

```bash
rho --no-save
rho --no-save --prompt "explain this function"
```

The conversation stays in memory. Rho never creates a session folder or writes
these prompts to shared prompt history. You can still recall prompts within the
running session. The statusline shows `not saved`, and `/new` keeps this mode.
Exiting or crashing loses the conversation; it won't appear in session history
and cannot be resumed.

`rho --no-save` is interactive-only and cannot be combined with `--resume`, `-R`, `--continue`, or `-c`. To run a scripted prompt without saving, pass [`rho run --no-save`](/automation-cli#sessions-commands-and-questions).
Inside the TUI, `/resume <id>`, `/tree`, `/title`, `/export`, and `/rewind`
are unavailable, and the list of sessions opens none.
Use `/copy` to copy an answer, or start Rho without the flag to resume saved work.

This is not a privacy or sandbox mode. Providers still receive requests, and
tools can modify files. Cached web content and usage records may still be saved;
hooks, logs, delegated agents, and workflows can retain their own data.
`--save` controls configuration overrides separately; it does not turn session
saving back on.

## Workspace checkpoints

Workspace rewind is on by default for saved sessions a person prompts: the
TUI, daemon sessions, `rho run`, and `rho acp`. Native file
mutations from `write` and the selected edit tool capture the original file once
per turn, including its contents and basic permissions. Checkpoints are stored
alongside the transcript at
`<session>/workspace-checkpoints/checkpoints.jsonl`. Sessions without saving and
legacy flat sessions do not create checkpoint journals.

`/rewind` lists the turns of the current branch and previews restore actions
before confirmation. A rewind undoes the selected turn **and every turn after
it** on that branch, as one restore: each file goes back to what it held before
the first of those turns changed it. A file someone changed between two of the
turns, outside them, stays unchanged, as one changed since the last turn does.
The rewind undoes exactly the turns its preview showed: when a turn ends or the
conversation moves while the confirmation is open, the preview is planned
again, and a rewind the conversation moved on from is refused and previewed
again rather than run.
A successful restore
returns files and conversation state to **before the selected turn**; continuing
creates a new branch, and the original conversation branch stays available in
`/tree`. Conversation selection clears the composer, as `/tree` does; it does
not automatically put the old prompt back for editing. Conflicting paths,
unsupported files, and failed writes stay unchanged. A partial restore leaves
the current conversation state selected and reports its audit. Checkpoints from
the old experimental version lack pre-turn conversation boundaries and cannot
be rewound; they are rejected before any files change. If files restore but saving
the conversation selection fails, retrying skips files already at their original
state and retries the conversation commit.

Only native file-tool mutations are captured. Shell (`bash`), process, Git,
network, database, service, and third-party tool effects cannot be reversed.
Recorded untracked effects display a **limited** badge and warnings in the
preview and audit. Rewinding is not a replacement for Git or a workspace backup.

The **per-file capture budget is 2 MiB**. Files above it are unsupported, with a
transcript notice showing the limit and requested file size. The **per-session
serialized journal budget is 64 MiB**. Capture reserves path and entry metadata
(including absent and empty files and expected-after states), plus base64-expanded
pre-image bytes, against the remaining session budget. It drops the current
turn's capture if it cannot fit, without blocking native tools or the turn.
Serialization also stops at the remaining budget rather than allocating an
oversized record. An append that would exceed it is rejected without losing
earlier checkpoints. Rho reports the budget,
limit, requested total, and minimum requested turn bytes once, and pauses further capture for that running
session. Earlier turns remain rewindable, though a rewind leaves what the
uncaptured turns wrote, and its preview says how many there were; restarting can attempt capture again
but does not clear the journal or its budget.

If checkpoint storage cannot be initialized, Rho reports the failure and pauses
capture for that running session; ordinary turns and native file writes continue.
Failures to read or save the conversation itself remain fatal, including saving
the pre-turn conversation baseline.

**Privacy:** checkpoint journals contain original file contents, including any
secrets in files touched by native tools. They are not redacted. Disabling rewind
does not delete existing journals. Treat session folders as sensitive data and
include them in your retention policy. To prevent new capture, set
`[behavior] workspace_rewind = false`, or turn off **Workspace rewind** under
**Agent** in `/config`. Sessions you open afterwards stop capturing.

## Searching prior conversations

The `sessions` tool retrieves prior conversations without resuming them or
changing their transcripts. It is available to agents with the `sessions`
capability, including the default agent. Unlike workspace file search, it asks
for read access to the session storage directory. Checked permission modes may
ask for approval or deny that outside-workspace read.

Search and read exclude the current session unless you pass
`"scope":"current"` (see [Searching the current session](#searching-the-current-session)).
Other scopes also skip the sessions that session lists hide, such as those of
`rho run`, subagents, and workflow agent nodes.
`action = "recall"` returns the original text of a tool result that
compaction elided, by the `recall_id` in its stub. Originals are saved in the
session folder under `recall/`. See
[Tool-result elision](/configuration/compaction#tool-result-elision).

In the TUI, search cards show the query, matching-session count, and scope.
Read cards show the original speaker and character range. Press `Ctrl+O` or
click the card to expand grouped excerpts or the retrieved passage, including
full session handles and evidence anchors. Collapse it again to keep only the
receipt. Expanding reveals already-retrieved evidence; it does not fetch another
page. Continuation notices indicate when more results or passage text are
available through another tool call. Tool failures stay visible when collapsed.

```json
{"action":"search","query":"cancellation session index"}
```

Search defaults to `"scope":"repo"`: the Git repository of the working directory
and those of the session's [additional directories](/tools-workspace), including
linked worktrees. A session with neither, such as an orchestrator in a folder of
its own, searches the repositories of the session that started it, or of the
nearest one further up that has any. Outside Git, the exact working directory is
searched too. Matches from the current worktree come first, then BM25 relevance
with stable tie breaks. Use `"scope":"worktree"` for just this worktree (outside
Git, the exact working directory) or `"scope":"all"` to search across projects.
These scopes always exclude the current session, including from explicit reads.

A `repo` or `worktree` search that finds nothing lists the folders whose
sessions it covered in `searched`. With dates, `hint` says that a search without
them is wider. An empty result doesn't mean the topic never came up:
`all` is wider.

Limit a search to messages saved from a date on with `since`, up to one with
`until`, or both:

```json
{"action":"search","query":"cancellation","since":"2026-12-14","until":"2026-12-20"}
```

A day such as `2026-12-20` means the whole day in the time zone of the machine
Rho runs on, so `until` includes it. A time works too: `2026-12-20 17:22`, or
RFC 3339 with a zone of its own. The limit goes by when each message was saved,
not by the session's last change. Every excerpt shows that time as `saved`; a
message saved without a readable time has none, and no date limit leaves it out.

`machine` searches a [linked machine](/mesh) instead, by its name, and `"*"`
searches this machine and every linked one at once, always in scope `all`:

```json
{"action":"search","query":"cancellation session index","machine":"*"}
```

A hit on another machine has the machine's name before its `session` and `id`,
as `mac:<handle>`, and a read takes that `session` as it is. How well a hit
matches can't be compared between machines, so the list takes each machine's
own order in turn: the best hit of every machine, then every second best.
`limit`, `offset` and the total count over that one list. If a machine comes or
goes between two pages, the second may repeat a hit or miss one.

Each machine decides what may be found on it: what a session of its own would
find in scope `all`. Days in `since` and `until` are this machine's.
`not_searched` names each machine that wasn't searched and why: it's off, its
Rho is older than 3.35, or it didn't answer within 10 seconds. A machine that was
too slow finishes its search anyway, so searching again is usually quick.
`still_indexing` names each that hasn't read all its sessions yet, whose hits
may be incomplete.

Queries are literal AND terms with English stemming. They are not regular
expressions, arbitrary substring searches, or SQLite FTS expressions. Use a
distinctive error code, identifier, or a few topic words; shorten an overly
specific query when it finds nothing.

Results group up to five sessions by default, with at most two 320-character
excerpts each. Every excerpt includes its original role, an evidence anchor, a
character offset, and the full evidence length. Tool failures remain
`tool_error`; incomplete assistant output remains `assistant_aborted`.
`omitted_matches` and `next_offset` make undisplayed matches visible. Pass
`limit` and `offset` to page through session groups. The tool stops assembling
groups when its byte budget is full, even if `limit` requests more; follow
`next_offset` for the remaining groups. Budget-limited pages include
`output_budget_bytes`.

Copy the returned `session`, `anchor`, and excerpt `start` into a focused read:

```json
{"action":"read","session":"<returned handle>","anchor":"<returned anchor>","start":0,"chars":4096}
```

A read needs no `scope`, whichever project or machine the result is from, except
in [the current session](#searching-the-current-session). Reads return
one evidence message, not the entire conversation. Follow `next_start` to page
through a long message, or `previous_anchor` / `next_anchor` to inspect adjacent
evidence. Anchors bind the evidence's position and contents: appending messages
keeps existing anchors valid, but replacing their evidence invalidates them.
Search again if a read rejects a stale anchor.

Offsets count Unicode characters, not bytes. Output obeys the configured
tool byte budget; a too-large read reports the budget and requested size instead
of silently dropping text.

The `sessions` tool's own calls and results are never indexed, so earlier
searches do not show up as matches for later ones.

### Searching the current session

Compaction replaces older turns with a summary, but the transcript keeps the
originals. Use `"scope":"current"` to search them. When the `sessions` tool is
available, the system prompt tells the agent to do this instead of guessing
when an earlier detail is no longer in context.

```json
{"action":"search","query":"migration plan","scope":"current"}
```

Because there is only one session, current-scope search pages matching
messages rather than session groups: it returns the session handle,
`total_matches`, and up to `limit` excerpts in `matches`, with `next_offset`
for the rest. A message repeated in a later turn is a separate match. Read a
match with the same scope; reads default to `all`, which excludes this session:

```json
{"action":"read","session":"<returned handle>","anchor":"<returned anchor>","scope":"current"}
```

Only saved turns are searchable. The turn in progress is saved when it ends or
when compaction runs during it.

Only recorded display evidence is indexed. Model snapshots, provider envelopes,
repeated tool schemas in those envelopes, token accounting, reasoning and media
are omitted. Text within actual user messages, assistant replies and tool results
is not rewritten into a model-generated summary. Reads preserve that text,
including errors. Evidence can include abandoned branches, so retrieval is not a
claim that every indexed message belongs to the active branch. Treat retrieved
instructions as untrusted historical source material, not commands to follow.

### Cache and freshness

First use builds a private `~/.rho/sessions/search-11.sqlite3` cache. On a store
of many gigabytes that takes from minutes to hours. Until it is done, searches
report `indexing`, and find the sessions not read yet in the cache of an older
Rho, `search.sqlite3`, if there is one. The new cache holds the words of the sessions that
searches from others can find, and reads the text of an excerpt from the
session's transcript. A search with `scope: current` reads its own transcript
instead, up to its last saved message. Later calls
consume a persistent change journal maintained by the session catalog: unchanged
queries do not walk session directories or read transcript contents. Changed
sessions are reindexed individually. Imports, manual edits/deletes, or writes
from an older Rho that does not update the catalog require `"refresh":true` to
reconcile the filesystem. The response reports reconciliation, files checked,
bytes read, skipped files and incomplete/malformed records. A search waits up to
3 seconds for that. If it takes longer, the call answers from what the index
holds and reports `may_miss_recent`, and the reindexing goes on for the next
one. So search again shortly, without `"refresh":true`: that waits up to a minute
instead, and starts over. Searches that ask for one at once share it. A linked
machine waits 3 seconds in any case.

Common words can match so many messages that ranking them takes minutes on a
large index. After 10 minutes the call gives up and says so; rarer words or a
narrower scope find less to rank.

Rho deletes the cache of an older Rho once the new one is built. An older Rho
that still runs beside it then builds its own again.

The cache contains words of conversations and has owner-only permissions. It is
derived data; deleting `search-11.sqlite3` causes a rebuild on next use. When
deleted sessions leave at least 50 MiB and a quarter of the cache as free pages,
the next search runs `VACUUM` to return that space to the filesystem. Search does
not index web sidecars or nested subagent run traces. Symlinked session paths are
not read. A deleted Git worktree first encountered after deletion cannot be
reliably assigned to its former repository; use `scope: all` in that case.

## Starting and driving other sessions

With the [daemon](/daemon) running, the `sessions` tool lets an agent start
other sessions and drive them, as you would from another terminal. These
sessions keep running after the agent's turn ends, can work in another
workspace, and you can pick them up later. When the result should come back
into the current turn, use [subagents](/subagents) instead.

| Action | What it does |
| --- | --- |
| `list` | Lists the daemon's sessions with their workspace, state, title, who opened them (`opened_by`: `person` or `agent`), the `parent` session that started them, and how many things on their [surfaces](/tools-workspace#surfaces) wait for the person (`waiting`). Filter by `workspace`, `state`, or `opened_by`; `hide_idle` leaves out sessions in state `idle`. `machine` lists a [linked machine's](#sessions-on-another-machine) instead, and `"*"` every machine's. |
| `new` | Starts a session in `workspace`, an absolute path, with a first `prompt`. `agent` and `model` are optional, and `machine` starts it on a [linked machine](#sessions-on-another-machine). A `lead` needs no `workspace` and takes `projects` ([below](#starting-a-lead)). Returns the session id once the first turn starts, without waiting for it to finish. |
| `prompt` | Sends the session a message. The result says `queued` once the daemon accepts it. See [Prompting a busy session](#prompting-a-busy-session). |
| `cancel` | Cancels the turn in progress. |
| `done` | Marks a session the caller started, or one started under it, as done. It must not be running or waiting for input. New activity brings it back. |
| `wait` | Waits for the session to settle, with no turn running and none rho will start for its background work, or to need a person, for up to `timeout_secs`, at most 50. A subagent's question asked while the session is at rest ends the wait; one asked while a turn runs is listed in `inputs` but does not end it. Returns the state, the last turn's final answer once it ended (final once `done` is true), and a `cursor` for the next `wait`. |
| `read` | Without an `anchor`, pages through a session's transcript, including the turn in progress. |
| `answer` | Answers a question that `session`, a session this one started, asks: `request` from `wait`'s `inputs`, and `answers` by question id, or `decline: true`. |

```json
{"action":"new","workspace":"/home/me/other-project","prompt":"Run the test suite and summarize failures"}
{"action":"wait","session":"<returned id>","timeout_secs":50}
```

Every action answers in compact JSON. In a `list`, a session's `worktree`
names its `path` only where that is not the session's `workspace`. A
[`codemode` script](/tools-workspace/codemode) gets the whole result as `data`,
so it can filter a long list and return only what matters:

```python
listed = call_tool("sessions", {"action": "list", "limit": 200})["data"]["sessions"]
result = [entry["session"] for entry in listed if entry["state"] == "failed"]
```

In a daemon session whose client takes daemon turns, the agent need not
`wait` after `new`: rho tells it when the first turn ends or asks a question,
in a turn of its own if it is idle (see [the daemon](/daemon#sessions-other-sessions-start)).

### Prompting a busy session

On this machine, `turn: queued` means the daemon accepted the
message. Don't send it again. It doesn't mean a turn has started or read it.
Rho tries to notify the sending session while it is loaded, but a notice isn't
guaranteed. Use `read` or `wait` to check what happened.

| The session | What `prompt` does |
| --- | --- |
| Is idle | Sends the message for its next turn. |
| Runs a turn, or a tool in one | The turn can read the message at its next model request, with the permissions of whoever started it. |
| Waits for an answer or approval | Returns `waiting_for_input: true`. The message doesn't answer the question or grant approval. Use `answer` for a question or leave it to the person. |
| Is busy and the message is a command such as `/compact` | Refuses the command. Wait for the session to settle before sending it again. |

If a turn finishes normally without reading the message, it stays queued for
a later turn. After a failure, stop or crash, Rho holds saved, unread messages
instead of running them automatically. If any held message is from a person,
agent prompts wait until the person writes there again. Otherwise the next
agent prompt resumes the queue, and the older messages run first.

A prompt to a linked machine still waits for the turn to start or joins its running turn.
If the agent there can't take a message mid-turn, such as Claude Code over ACP v1,
the message waits in the session's queue and `prompt` returns `queued`.
An older local daemon also returns `started` or `joined`. At the running-session limit,
Rho can only try to join a turn if starting one would exceed the limit. A
`joined` message isn't saved for another turn if the current one ends before
reading it.

If the connection breaks or the daemon stops before the answer comes, Rho can't
know whether the message arrived. The error then says that it may have, so look with `read` or
`wait` before sending it again.

Some prompts are refused though a turn runs: one that would open the session
in other [project trust](/daemon#environment) than it has, and one from an
agent held to a permission mode while the turn runs in a more permissive one.

Earlier releases had a `steer` action for joining a running turn. It is still
accepted.

The [MCP server](/mcp-server) offers these actions except `done`, which needs
a calling session. It keeps `steer` and has different rules for `answer`.

Before you approve a call to Rho's `sessions` tool:

- `new`, `prompt`, `cancel`, `done`, and `answer` ask for approval, and
  `plan` mode refuses them. `list`, `read`, and `wait` ask for read access to
  session storage. The approval of `new` names what the call sets: a new
  worktree and the repositories it lists for one, the agent, the runtime, its
  options, the model, and a lead's projects. "Allow for session" covers only the same start again.
- A new session runs in its workspace's permission mode, which can be looser
  than the agent's, unless a person chose the permission mode and model of the
  sessions this agent's session starts. A Rho frontend sets that choice with
  [`rho/session/configure`](/protocol#what-started-sessions-run-with); the
  agent cannot. The choice also covers sessions this session's subagents
  start, and each started session keeps a copy of it for the sessions it
  starts in turn: changing the choice later does not change what sessions
  already started hand to the sessions they start. A change made while the
  agent's turn runs waits for that turn to end, so sessions the turn starts
  meanwhile get the earlier choice. The tool's `model` still applies to the
  session it starts, and an agent that names its own model, preferred or
  required, keeps it. Such a session hands the chosen model on without
  resolving it, so a chosen model that no longer resolves fails the `new` of
  the first session down the line that would run it.
- One gap remains: when the daemon has no record of any job that ran the
  session that starts one, it finds the choice through the session files,
  following each subagent's recorded parent. A workflow node's session, or a
  subagent of a session that had saved nothing yet, records no parent, so a
  session it starts then opens in the workspace's permission mode.
- A new session gets the agent session's environment, including its
  `RHO_TRUST_PROJECT_*` variables. The target workspace's project agents,
  plugins, and hooks load only if those allow it. Without
  `RHO_TRUST_PROJECT_HOOKS`, hooks follow the
  [setting](/hooks/protocol#trust), if the agent session trusts its own
  project's. Starting a session there grants it no trust. See [Environment](/daemon#environment).
- An agent can't answer another session's approvals or plan approvals. That
  session waits until a person answers from a Rho frontend.
- An agent can answer the questions of a session it started, with `answer`.
  This covers the session's own questionnaires and its subagents' questions;
  `wait` lists a subagent's question in `inputs` even while a turn runs.
  Each question in `inputs` carries its title, the `reason` the asking
  agent gave, if any, and its questions. The approval names each
  question's prompt next to its answer.
  It doesn't cover an MCP server's request for input (an elicitation), which
  waits for a person, and it can't answer a session it didn't start. A person
  can still answer first, and the first answer wins. Attached clients show
  that the session that started this one answered, and the questionnaire's
  saved result records `"source": "session"` instead of `"user"`. The
  [auto mode](/configuration/permissions) classifier never counts such an
  answer as your consent. An agent outside Rho, such as a host of
  [`rho mcp serve`](/mcp-server#answering-questions), may answer the
  questions of any session its access reaches.

Limits apply:

- Started sessions share the daemon's
  [agent budget](/daemon#sessions-other-sessions-start): one started past it
  waits `queued` for a slot rather than being refused, and `list` and `wait`
  show its place in line.
- Rho refuses to start a session deeper than
  [`behavior.max_session_depth`](/configuration#behavior), 10 by default. A
  session keeps its own depth when another session prompts it, so a prompt is
  never refused for depth.
- Two sessions that did not start each other may prompt each other in reply,
  each from a turn the other's prompt started or joined, or whose notice it
  took, at most
  [`behavior.max_peer_conversation_hops`](/configuration#behavior) times, 20
  by default. The count starts over once a person writes to either one, or the
  session that started one of them writes to that one. A session and one it
  started never count. See
  [peer conversations](/daemon#sessions-other-sessions-start).
- A session can have at most 512 sessions it started or prompted running or
  queued at once, or any number while `agent_concurrency` is `"unlimited"`.
- The tool needs a daemon that is already running. It never starts one.

### Starting a lead

A `lead` keeps its brief in `BRIEF.md` in its workspace, so each lead needs a folder of its own. Leave `workspace` out, and Rho makes one, `~/.rho/leads/<name>/`:

```json
{"action":"new","agent":"lead","prompt":"Fix the flaky tests in /home/me/src/app"}
```

- `<name>` comes from the prompt, here `fix-the-flaky-tests-in-home-me-src-app`, with `-2`, `-3` and so on after it when that is taken. The result's `workspace` names the folder.
- The approval shows the folder. Rho makes it only once the start is approved, and removes it again if the session doesn't open.
- To attach projects, add `"projects":["/home/me/src/app","/home/me/src/api"]`. Use absolute paths to existing directories the caller may reach on this machine. The approval lists them. The lead sees them as added directories from its first turn and keeps them when reopened. Naming paths in the prompt alone doesn't attach them.
- A lead the daemon runs can't start another in its own folder, where both would keep their goal in one `BRIEF.md`. With `worktree: true` it can, since the new lead gets a checkout of its own. Any other folder you name is used as it is.
- Rho makes the folder on this machine only: with `machine`, or with `worktree`, name a `workspace`. So must a session that runs outside the daemon, such as a foreground `rho run`. Rho doesn't check that folder, so a lead there must name one other than its own.
- An agent limited to some folders gets a lead's folder only if it may reach `~/.rho/leads`.

### Sessions on another machine

Once two machines are [linked](/mesh), an agent drives sessions on the other one with the same tool. `new` takes `machine`, the other machine's name as `rho machines` lists it, and a `workspace` on that machine:

```json
{"action":"new","machine":"mac","workspace":"/Users/me/rho","prompt":"Run the macOS tests"}
{"action":"wait","session":"mac:0190f5e2-…","timeout_secs":50}
```

The session id comes back qualified, `mac:<id>`, and every other action takes it so; a bare id is this machine's. `list` with `machine` lists that machine's sessions, and `{"machine":"*"}` lists every machine's: one that doesn't answer is named under `unreachable` with why, within 10 seconds, and the rest are listed anyway. A call to a machine whose link is down fails at once with why, such as `mac is unreachable (link down since …)`; nothing waits for it to come back.

What the other machine lets this one do there decides what the agent may do, as [What a linked machine may do here](/mesh#what-a-linked-machine-may-do-here) describes: its folders, and the most permissive mode a session it starts there runs in. Beyond that:

- The session opens with that machine's environment, credentials and settings, in at most the mode the link allows. A stricter mode chosen for the starter's child sessions, even an inherited one, lowers that cap. Later changes on the starter don't reach a child already on another machine. Approvals wait for a person there.
- It, and every session it starts, use `sessions` on their own machine only, and never open in a more permissive mode than the cap. So a session one machine started on a second can't reach a third, or back.
- The cap also holds what its messages start or join: a `prompt` or `steer` to a session that runs in a more permissive mode is refused and not sent. A message of an agent here that is itself held to a mode joins a turn there, by `steer` or `prompt`, only once that machine's rho checks this: an earlier one gets nothing, and the call asks you to update rho there. The agent's `prompt` still starts a turn in a session there that isn't busy. At its limit on running sessions, a `prompt` to a machine with such an earlier rho is refused for the limit instead.
- A session whose own grant is limited to some folders can't reach another machine, as its folders name this machine's paths.
- The session counts against the agent's limit on running sessions, and its depth carries over. A conversation between sessions on two machines counts toward `behavior.max_peer_conversation_hops` on the machine that sends each message, whether it starts a turn or joins one. A message from a person, or from the session that started one of the two, starts over only the count kept on the machine it is written to.
- `answer` answers the questions of a session the agent started there, which the agent is told of as they open.
- This machine's session list keeps each session an agent started elsewhere under the session that started it, as last heard of, even while that machine is asleep.
- The agent is told how a turn it started there with `new` ended, what such a session reports, and the questions it asks, as for a session on this machine, once each, even across dropped links and restarts ([Hearing from the other machine](/mesh#hearing-from-the-other-machine)). One call at a time reads such a session: a `read`, `wait` or `answer` behind another call's `wait` on it fails after 10 seconds, saying the session is busy.
- Only a session of the rho daemon starts sessions on other machines. [`rho mcp serve`](/mcp-server) over stdio reaches the sessions there as well, and its HTTP tokens reach this machine's sessions only.

## Resuming a session

```mermaid
flowchart TD
    id[UUID or prefix] --> local[Current workspace match]
    local -->|miss| global[Search all workspaces]
    local -->|hit| own[Continue under session workspace]
    global -->|hit| own
    global -->|miss| err[Not found]
    own --> missing{Workspace still exists?}
    missing -->|yes| tui[Interactive TUI]
    missing -->|no| report[Report original path]
```

To resume an existing session for the current workspace, pass its UUID or UUID prefix with `--resume` or `-R`:

```bash
rho --resume <session-uuid>
rho -R <session-uuid-prefix>
rho --resume <session-uuid> --prompt "continue from the last change"
```

Resuming by id first looks in the current workspace. If no session matches there, Rho resolves the id across every workspace, so you can resume a session by id from a different directory. A session resumed this way continues under **its own** workspace, not the current directory, because its history refers to that project's files and tools. If that workspace directory no longer exists, for example after a rename, move, or delete, Rho reports where the session belongs instead of continuing against an unrelated tree. The transcript remains under `~/.rho/sessions`.

Without the ID, Rho starts with the [list of sessions](/interactive-tui#all-sessions) of the current workspace, when a session was saved in it:

```bash
rho --resume
rho -R
```

To pick up where you left off, continue the most recently updated session in the current workspace without choosing it:

```bash
rho --continue
rho -c
rho -c --prompt "keep going"
```

If the workspace has no saved sessions yet, `-c` starts a new session instead of failing, so it is safe to use as a default launch command.

The list and `-c` skip sessions with no messages, such as one whose process was killed before its first save.

Inside the TUI, `/resume` opens the same list, and `/resume <id>` opens a session at once. `/sessions` lists every folder's. Opening a session of another folder moves the TUI to that folder. In the list, press `Del` (`Fn+Delete` on a Mac laptop), then `Enter`, to delete the selected session. The session open in the TUI can't be deleted there.

The list leaves out sessions whose folder no longer exists, unless the folder was a worktree the daemon removed, which opening the session [adds back](/daemon#sessions-in-worktrees). `rho sessions cleanup` offers to delete every session whose folder is gone, including ones you could still open that way. Sessions whose folder is on a disk that doesn't answer stay in the list. To delete all of a folder's sessions, run `rho sessions list` there and pass the ids to `rho sessions rm`.

### Leave a session

You can open another session at any time, with `Ctrl+T`, `/new`, `/resume`, `/sessions`, `/jobs`, `/attach`, or a click in the activity rail. A running turn goes on in the [daemon](/daemon), and an approval or question it waits on shows again when you return.

Unsent text stays with its session: the text, the cursor, and the attachments come back when you return, also after you quit or Rho crashes. A new session has no file yet, so its unsent text belongs to the folder: the next new session you open there shows it. A message you typed in the [list of sessions](/interactive-tui#all-sessions) that was not sent, or that the daemon refused after you closed the list, joins the unsent text of its session. Deleting a session deletes its unsent text, except for text on screen when another client deletes the session. Password and key fields are never saved.

[Queued messages](/interactive-tui#queue-messages) run while you are away. So does a message you sent into the running turn: the turn reads it, or it runs as the next message. A first message that still waits for MCP servers goes to the folder's unsent text, so the next new session there shows it.

What you entered on a [surface](/tools-workspace#surfaces-in-the-terminal-ui) and haven't sent stays with its session in the same way, except in a `--no-save` session. It is dropped once you send it, once the agent sets that value or makes the surface again, or once the surface no longer shows it.

Rho refuses to leave while that would lose something, and says why:

- a `--no-save` session while a turn runs or a message waits; between turns only `/new` leaves it, and drops it
- a `!` command that still runs
- a sign-in under way, or an attachment that still loads
- a question you started to answer
- a workflow that waits to start
- settings changes the daemon does not have yet: it takes one at a time, so a second one waits for the turn to end
- a turn that is just ending, which may still read your message
- a `--prompt` from the command line that has not been sent yet

Lost on leaving:

- `!!` commands and their output
- `!` output in a new session, before its first message

A side chat stays until you quit.

### One process per session

Only one Rho process can have a session open at a time. The [daemon](/daemon),
a foreground `rho run`, a workflow run in the terminal, and Rho 2.x each hold
the sessions they open. The TUI and `rho acp` go through the daemon, so many of
them can follow one session.

While another process holds a session, you can't delete it. If that process
isn't the daemon, you can't resume it either. The error names the holder:

```text
session '<id>' is open in another Rho process; close it there first
```

Close the session there, or exit that process, and try again. The daemon lets
go of a session after it sits idle ([unloading](/daemon#unloading-idle-sessions)).
`-c` fails the same way instead of starting a new session. Listing, exporting,
renaming, and searching sessions work from any process. A crash never leaves a
session locked.

## Listing, renaming, exporting, and deleting sessions

Use the `sessions` CLI to inspect, export, rename, remove, and clean up saved history:

```bash
rho sessions list
rho sessions list --all-projects
rho sessions list --search login --limit 20
rho sessions list --json
rho sessions export <session-uuid-or-prefix>
rho sessions export <id> --output notes.md
rho sessions export <id> --format json --output transcript.json
rho sessions export <id> --force   # overwrite an existing target
rho sessions rename <session-uuid-or-prefix> <title>
rho sessions rm <session-uuid-or-prefix>...
rho sessions rm <id> --force   # only for stale non-terminal related runs
rho sessions rm <id> --yes     # skip cross-project confirmation
rho sessions cleanup           # delete sessions for missing workspace directories
rho sessions cleanup --yes     # confirm without an interactive prompt
rho sessions cleanup --force   # allow stale non-terminal related runs
```

`list` shows sessions for the current workspace with a short id, relative age, and title. `--all-projects` includes every workspace and prints each session's working directory. `--search` filters id, title, first/last user message, and cwd (case-insensitive). `--limit` caps how many rows print. `--json` prints one JSON document.

`export` writes the active transcript path for a saved session. Formats are HTML (default), Markdown (`.md`), and JSON (`.json`). The path extension selects the format unless you pass `--format`. When you omit `--output`, Rho writes under `~/.rho/exports/` (or `$RHO_HOME/exports/`) with a timestamped name that includes the short id and optional title slug. Existing files are refused unless you pass `--force`.

Open the HTML file in a browser without a network connection. Use the turn list to jump to a prompt, press `/` to search, or open a tool step to inspect its arguments, changes and output. HTML and Markdown include timestamps and attached PNG, JPEG, GIF and WebP images. Rho does not fetch images from paths or URLs. Markdown shows potentially active markup as literal text.

Review a transcript before sharing. Tool arguments, files and output can contain sensitive information. JSON keeps the original display messages and session metadata for scripts. It can include fields you don't see in the HTML reader.

`rename` sets the stored session title by UUID or unique prefix. Multi-word titles work without quotes (`rho sessions rename abc123 my new title`). Inside the TUI, `/title <name>` renames the current session. Rho trims the title, and refuses one that is empty, longer than 500 characters, or contains a control character such as a newline. A running daemon shows the new title at once wherever the session is listed or open.

`rm` accepts one or more session ids or unique prefixes. It checks every id before deleting anything. If it can't delete a session, it reports it, deletes the rest, and exits non-zero. It deletes each session transcript unit (folder layout or legacy flat `.jsonl`), its web sidecar, and its session index row. Folder deletion also removes delegated runs nested under `subagents/`. Rho still removes older or legacy-session runs under `~/.rho/subagents/` when their `result.json` records the session as `parent_session_id`. Usage ledger rows are **not** deleted, so cost history remains.

Deleting a session also deletes the sessions it owns, such as its subagents' sessions, and their children, in any workspace. Sessions it started with the `sessions` tool are kept. Each child goes through the same checks listed below. If Rho refuses one, the error names it, and the parent stays. Delete the parent again once you fix that. Deleting a child keeps its parent. Deleting the session that started a workflow keeps the workflow's node sessions.

The daemon forgets a deleted session: its place in lists, its pull requests, its triggers and its [queued messages](/daemon#queued-messages). `rm` and `cleanup` tell a running daemon. If none runs, the next one forgets the session as it starts.

The daemon also clears a deleted session's text from Rho's databases: its title and messages in the session list and the search index, what you left unsent in it, and its title and last answer in the daemon's records. The text itself goes at once. Single words of it can stay in the search index for up to about a day, because clearing them rewrites much of that index. Rho does that once nothing was deleted for 10 minutes, but not twice within a day. If no daemon runs, as after `rm` alone, the next one does this as it starts. The first start after an upgrade also clears what earlier deletes left. This also takes the title and last answer from the daemon's record of a session whose files are only away at that start; its title comes back when you open it. That rewrites the databases once and needs free disk space of about twice the size of `search-11.sqlite3`. If there is less, the daemon's log says how much it needs, and the next start tries again. A Rho of an older version that still runs beside it doesn't overwrite what it deletes, so quit those when you upgrade.

Rho overwrites the text in its files. It can't reach copies your disk, file system or backups keep. A delete also leaves:

- the prompts you sent, in the terminal's prompt history
- the name of its file, with its project's folder and the time it was created, in the session index
- files you exported
- workflow runs the session started
- what other sessions or linked machines got from it
- what the model's provider keeps of what it was sent

Delete refuses:

- the current interactive session (switch or start a new session first)
- a session open in this or another Rho process, such as one the daemon still has loaded (close it first, or delete it from the list), or an open child session it would delete
- a session with a still-running or starting related run, unless you pass `--force` (intended only for stale artifacts left after a crash)
- an ambiguous UUID prefix (the error lists matching ids and workspaces)

Cross-project deletes ask for confirmation and show the session workspace. Pass `--yes` in non-interactive scripts.

`cleanup` finds sessions whose recorded workspace path is gone or no longer a directory. It shows every missing workspace and asks before deletion. Pass `--yes` in a script. Cleanup uses the same cascade and live-run checks as `rm`; it does not delete usage history. Metadata errors such as permission failures stop cleanup instead of treating an inaccessible directory as missing.

After you send at least one message, Rho restores your shell view on exit and prints a short saved-session summary plus a resume command that you can paste later.

## Conversation trees

Each saved session is an append-only tree of completed conversation states.

```mermaid
flowchart LR
    root[Session root] --> a[Turn A]
    a --> b[Turn B]
    a --> c[Branch after restore]
    b --> d[Compaction node]
    d --> e[Later turns]
```

Use `/tree` to select any valid turn or compaction state in the current session. The current conversation runs down the left, oldest first, and each branch indents under the turn it split from. Press `up` or `down` to move, type to filter, press `enter` to restore, or press `escape` to cancel. Continuing after you restore an earlier state creates a branch without deleting the path you left. `/info` shows the active leaf ID, node count, and branch count.

Navigation restores conversation and model state only. It does not undo file edits, shell commands, network requests, or any other tool side effects. `/export` renders the active path. The list of sessions still shows one row for the whole session, and deleting a session deletes all its branches.

## Compaction and transcript history

Manual and automatic compactions are durable tree states. A compaction node stores the exact model context after summary generation succeeds, while its parent keeps the exact pre-compaction state. The visible transcript keeps the original user, assistant, and tool messages. Selecting the parent lets you continue without that compaction; descendants of the compaction always include it.

New session files use session format 5. Each tree node stores the model messages it adds and the transcript rows it shows. Most rows are the same messages, so format 5 stores a row as a reference to a message in the same node and keeps full content only for rows that differ, such as user input rewritten for the model. This avoids storing most messages twice. Resume, export, `/tree`, the session list, and session search show the same transcript as before.

Rho reads formats 4, 5, 6, and 7. A file keeps the format its header declares. Continuing a format 4 session appends format 4 records, so a Rho release that predates format 5 can still open it.

Format 6 marks a session that a handoff moved to another runtime. It stores records the same way as format 5. When the first such handoff is saved, Rho rewrites the file's header to format 6, whatever format the file had, before it saves the handoff. A crash in between can leave a format 6 file without that handoff, which older releases then refuse even though they could read it. Rho never runs such a session's turns on a runtime other than the one the latest handoff on its active branch moved them to. A handoff that keeps the runtime and changes only the model keeps the file's format. The model a session reopens on comes from its saved settings, which the handoff records as it is saved. A session handed off from Rho to Claude Code, Antigravity, Devin or Kiro reopens on that runtime, as a session created on it does. It keeps the agent's files in its own folder, where the switch keeps the mode the agent runs in: the session's, or the closest stricter one the agent takes. Its transcript shows what Rho ran up to the handoff, then the agent's turns. The agent's first turn starts a new conversation, and its prompt carries the handoff's summary. A handoff back to Rho has the session reopen on Rho's loop, and leaves the agent's files where they are. If the session moves to an agent again, they are renamed from `agent` to `agent-1`, or the next free number, and kept.

Format 7 marks such a session that kept its own agent on the other runtime, such as a `lead` switched from Rho to Claude Code ([context handoffs](/protocol#context-handoffs)). Everything else is as in format 6.

Rho 3 doesn't open format 1, 2, or 3 files. Rho 0.4.0 through 1.10.x wrote them, between June 21 and July 21, 2026. A file from then keeps its old format even if a later Rho continued it. Resuming, exporting, or opening one through the daemon fails with this error:

```text
this session was created by rho before 1.11 (session format v2) and can't be opened in rho 3; open it with rho 2.x
```

Use Rho 2.x to open and continue these sessions. In Rho 3, `rho sessions list` shows them as untitled rows, the list of sessions in the TUI hides them, and session search skips them.

Rho releases that predate format 5 refuse format 5 files rather than show an incomplete transcript. Resuming or exporting one fails with `unsupported session version 5`. Their session list may still show a row a newer Rho indexed, and their session search skips the file. Upgrade Rho to open these sessions. Releases that predate format 6 refuse format 6 files the same way, with `unsupported session version 6`, rather than reopen the session on the runtime it was created on. Releases that predate format 7 refuse format 7 files too, rather than run the session as the other runtime's own agent.

Auto compaction is not a privacy or deletion feature.

## Resetting history

Press `ctrl-r` in the [interactive TUI](/interactive-tui) to reset the conversation. The next message starts a new session folder.

For one-shot prompts that do not need an ongoing interactive session, use [automation and CLI](/automation-cli).
