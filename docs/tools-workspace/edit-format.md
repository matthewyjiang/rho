---
title: Edit formats
---

Parent: [Tools and workspace](/tools-workspace).

Rho exposes exactly one file edit tool, chosen by
[`behavior.edit_tool`](/configuration#edit-tool). Each format is registered
under its own tool name:

| Format | Tool | Shape |
| --- | --- | --- |
| `str_replace` | `str_replace` | Exact `old_string` to `new_string` replacement in one existing file |
| `apply_patch` | `apply_patch` | Codex-style patch document with add, delete, update, and move sections across files |

Use the edit tool for targeted changes to existing UTF-8 files. Use `write` to
create a path or replace a whole file. Do not use shell or Python to rewrite
UTF-8 sources that the edit tool can express.

## `str_replace`

`str_replace` takes `path`, `old_string`, `new_string`, and an optional
`replace_all`. By default `old_string` must match exactly once; with
`replace_all` every match is replaced. An ambiguous match fails and names the
lines it found. Matching treats CRLF and LF newlines as
equal, and the write keeps the file's existing newline style.

## `apply_patch`

`apply_patch` takes one document in `input`:

```text
*** Begin Patch
*** Update File: src/app.py
@@
-print("hi")
+print("Hello, world!")
*** End Patch
```

Sections start with `*** Add File:`, `*** Delete File:`, or `*** Update File:`
(optionally followed by `*** Move to:`). Paths may be absolute or relative to
the working directory. The selected permission mode checks every affected
path, including both ends of a move, before any file changes. `Add File`
targets must not exist.

## Reads and results

`read_file` returns numbered `N:line` rows under a plain path header, and
`grep` content mode groups `N | text` match previews under each path. Rich
documents and images are not text-editable; see
[documents and images](/tools-workspace/documents-and-images).

After an edit, the agent reads what it can't already know: how many lines the
file has now, the numbers of the lines that changed, and each changed place
with two lines around it. The middle of a long replacement is what the agent
just sent, so the result names those lines instead of repeating them. When
there are too many places to show, the result says how many it leaves out. `write`
returns only the line count. If an editor connected over ACP changed the text
as it saved, for example by formatting it, every one of these tools says so and
shows the lines that differ from what the agent sent.

Unified diffs are tool metadata for UI cards. They are not repeated in
model-facing content. In the interactive TUI, added and removed lines wash
toward the theme's green/red when RGB is available. Unhighlighted tokens sit on
that wash, or use the add/remove color if there is no wash. Signs stay
theme-colored, syntax roles keep their colors, and diff headers use the accent
color.

## Files that changed

`write` refuses to replace a file whose contents changed since the agent last
saw them. Nothing is written, and the error tells the agent to read the file
again.

- Contents count, not times: a file that was touched, or changed and changed
  back, is not refused.
- Reading any part of a file counts as reading all of it as it was then. So
  does writing it.
- An edit shows the agent only the text it matched. If the file held a change
  the agent had not read, it still has to read the file before a `write`.
- The agent's own shell commands count as changes too, such as a formatter or
  `git checkout`.
- A file the agent never read or wrote is replaced without a check, and a
  deleted file is made again.

Each session and each subagent remembers what it saw for itself. The memory is
kept in the session's folder, so it lasts when the session is closed and
resumed; a fork starts with a copy. A session that is not saved, or that uses
a legacy flat transcript, forgets it when it closes.

## Removed `hashline` format

Rho 3.0 removed the legacy `hashline` format and its `edit` tool. A config
that still sets `edit_tool = "hashline"`, under `[behavior]` or a
`[providers.custom.<name>]` table, is a load error naming the key. Saved sessions that contain `edit` calls
still resume, and those calls render as generic tool cards.

## Related

- [Search tools](/tools-workspace/search) - `grep` content mode previews
- [Tools and workspace](/tools-workspace) - when to prefer an edit vs `write`
