---
title: Transcript display
---

Parent: [Interactive TUI](/interactive-tui).

The interactive TUI owns the transcript viewport while it is open. Scroll with
the built-in controls, not the terminal's scrollback, and use
[in-app find](#find-in-the-transcript) instead of the terminal's search. When
you exit, your previous shell view returns. If a session exists, Rho prints
only a short saved-session summary. To keep the transcript in your terminal's
scrollback instead, use [minimal mode](#minimal-mode).

When you resume a long session in the full-screen TUI, Rho opens the newest
messages first and loads earlier ones as you scroll up, keeping your current
row in place while they arrive. `Ctrl+F` searches earlier messages too,
`Ctrl+Home` loads back to the true start of the chat, and `/copy` gathers
earlier output before opening its picker; press `Esc` to cancel a jump or
`/copy` load. [Minimal mode](#minimal-mode) still loads the full history up
front because your terminal owns scrollback.

```mermaid
flowchart TD
    stream[Provider and tool stream] --> md[Markdown and cards]
    md --> view[Transcript viewport]
    view --> follow{Following bottom?}
    follow -->|yes| live[Live row above spinner]
    follow -->|no| jump["Jump to bottom control"]
    jump --> view
    view --> copy[Selection or code COPY]
```

## Scroll and follow

| Control | Action |
| --- | --- |
| `pageup` / `pagedown` | Scroll the transcript viewport |
| Mouse wheel | Scroll the transcript viewport |
| `alt-pageup` / `alt-pagedown` (default) | Go to the previous or next message you sent |
| `ctrl-home` (default) | Go to the top |
| `ctrl-end` (default) | Jump back to the live bottom |
| Left-click and drag | Select text; copy on release |

The jump binding is `keybindings.jump_to_bottom` in `~/.rho/tui.toml` (default `ctrl+end`).
It must differ from `open_editor`. The other three are `previous_message`,
`next_message`, and `jump_to_top`. If your config already gives one of their
keys to another binding, that binding keeps the key. Restart Rho after
keybinding changes.

A message you go to shows on the first row and stays there while a reply
streams in. After your last message, `alt-pagedown` goes to the live bottom.

### Live bottom vs manual scroll

- **Following the bottom:** transcript content stops one row above the spinner
  so the activity rail stays clear.
- **Scrolled up:** the full last visible row stays drawn wherever the spinner
  and jump control are not painted.
- **Away from the bottom:** Rho overlays a right-aligned control such as
  `↓ jump to bottom  ctrl+end` on the last transcript row. Only that control's
  cells are covered.
- **While the spinner is up:** it is similarly overlaid on the left, including
  when the parent turn is idle but background agents or jobs remain.

Press the jump binding or click the button to resume following live output.

## How a turn ended

A turn that answered ends with its reply. One cut short closes with a line that
says how it ended and how long it ran:

| Line | The turn |
| --- | --- |
| `Stopped after 46.7s` | Was stopped, by you or as the daemon stopped |
| `Failed after 6.1s · ↑ to try again` | Failed, for the reason in the error above. `up` brings the prompt back without sending it; the hint shows only when it does |
| `Stopped after 3.2s · content filter` | Was stopped by the provider's content filter or safety check, such as an Anthropic `refusal` |
| `Stopped after 12.4s · token limit` | Reached the provider's output token limit, so the reply is cut off |
| `Stopped after 2m 03s · step limit` | Used all its model steps before it answered |

When you reopen a session, each of them still says so, under the reason if it
failed, without the hint. One that ran out of time reads
`Failed after 5m 00s · time limit`. In a session on another runtime, only the
last turn does.

The view of a subagent that failed or was stopped closes with the same line.

## Cards from the keyboard

Press `alt-o` to select the lowest tool card or code block on screen. A mark
beside it shows which one is selected, and your draft is kept.

| Key | Action |
| --- | --- |
| `up` / `down` | Select the previous or next tool card or code block, also off screen |
| `enter` | Open or close the card. Opening one closes the one that was open |
| `c` | Copy all of the card's output, or the whole code block |
| `esc` | Return to the message box, or go to a question that waits if the box is empty |

Scrolling works as usual meanwhile, and the selected card stays in place while
a reply streams in. A question or approval that opens waits above the hints,
so no key you press for a card answers it. Press `tab` to go to it.

`ctrl-o` still opens and closes the latest card without selecting it. The
binding is `keybindings.select_card` (default `alt+o`).

## Find in the transcript

Press `ctrl-f` to search the transcript. A `find` prompt replaces the composer
until you close it; your draft is kept.

| Key | Action |
| --- | --- |
| Type | Highlight every match and scroll to the nearest one above where you were reading |
| `up` / `down` | Move to the previous (older) or next (newer) match, wrapping at either end |
| `pageup` / `pagedown`, `ctrl-end` | Scroll as usual while the prompt stays open |
| `enter` | Close search and keep the current position |
| `esc` | Close search and return to where you started |

The prompt shows the focused match number and the total, such as `3/17`. When
nothing matches, or you clear the query, the view returns to where you started.

Search looks into folded tool cards too. A match in one opens the card while
you are on it, and the card folds again when you move on or press `esc`.
`enter` leaves it open.

Matching ignores case and finds text as it is drawn: a match cannot span a
wrapped row, and text hidden by hidden reasoning or zen mode is not searched.

In a long session the prompt shows `indexing` until every row and folded card
is searchable. Matches in older ones appear as they are reached.

The binding is `keybindings.search_transcript` in `~/.rho/tui.toml` (default `ctrl+f`).

## Markdown and structure

Assistant Markdown renders in the feed as it streams.

| Feature | Behavior |
| --- | --- |
| ATX headings `#` … `######` | Syntax markers are dropped. Each level has its own color. H1–H3 use stronger emphasis |
| Code fences | Bordered blocks with a top-right `COPY` control that highlights on hover |
| Mermaid fences | Terminal diagram art when supported; see [Mermaid diagrams](/interactive-tui/mermaid) |
| Display and inline math | TXM Unicode art for closed `$$...$$` and single-row `$...$`; see [Math rendering](/interactive-tui/math) |
| Strikethrough `~~...~~` | Struck out, where the terminal can |
| Tables and ordinary Markdown | Wrapped to the pane width |

Heading-like text inside code fences, or invalid heading lines, stays literal.
In inline prose, backslash-escaped punctuation stays literal: `\*not emphasis\*`
displays as `*not emphasis*` without italics. Backslashes inside code spans and
math contents are preserved for those syntaxes.

### Write previews

While a `write` call's inputs stream, its card shows the destination path and
received file content, including a partial final line. This is proposed content,
not a diff against the existing file. When the tool completes, the card shows the
actual file diff. Interrupting generation retains the received content without
executing the unfinished write.

### Codemode script generation

A `codemode` card shows decoded, syntax-highlighted script source as the model
generates its argument, before execution starts. The collapsed preview follows
the newest source rows as they arrive, including partial lines; Ctrl+O expands
the card to inspect the full received source. This preview is not a stream of
nested-tool execution progress. See [Codemode](/tools-workspace/codemode#in-the-tui).

## File paths

A path that names a file in the session's workspace is drawn with its folders
and any `:line` dim and its file name in the theme's accent color, and links to
the file. It shows as written: Rho does not shorten it, so selecting it copies
the real path. On the user message bar, where the accent color would be hard to
read, a linked path is underlined and its file name is bold.

Paths link in:

- assistant prose, list items, and table cells
- inline code that holds exactly one path, such as `` `src/main.rs:42` ``
- a tool card's primary argument, such as `read_file(crates/api/src/lib.rs)`
- user messages, which show what you typed, so any path in them can link

In assistant replies they stay plain in fenced code, headings, link labels, and
emphasis, and on tool cards in shell commands. A leading `@`, as the file
picker inserts, stays outside the link.

A path links when it is relative to the workspace, or absolute and inside it,
and has an extension or a folder: `src/main.rs`, `docs/guide.md:12`,
`scripts/release`. On Windows, `C:\` drives and `\` separators count too.
`~/` paths, paths that climb out of the workspace, and paths naming no file stay
plain text. Rho follows symlinks when it checks a path, so the link opens the
file the path leads to, and a path that leads out of the workspace stays plain.
A `:line` (or `:line:column`) suffix is styled with the path, but the link
opens the file, not the line.

Rho checks whether paths exist in the background, never while drawing. A reply
and a running tool card get their links once they finish. A path that named no
file is checked again when the next turn ends, so a file the agent creates
gets linked then.

Links use the OSC 8 terminal hyperlink sequence with a `file://` URL that
carries the host name. Ctrl+click or Cmd+click opens one in terminals that
support OSC 8, such as WezTerm, kitty, iTerm2, Ghostty, Windows Terminal, and
VTE-based terminals like GNOME Terminal. While Rho captures the mouse, many
terminals need Shift held as well. Terminals without OSC 8 ignore the sequence
and show the styled path. In [minimal mode](#minimal-mode), rows written to
scrollback keep the links they had when written. Rho never redraws
scrollback, so a path that scrolls up before its check finishes, such as one
near the top of a long reply that is still streaming, stays plain.

### File-type icons

With icons on, a Nerd Font icon for the file's type comes before each
linked path. Rust, TypeScript, JavaScript, Python, Markdown, JSON, config
files (TOML, YAML, INI), shell scripts, lockfiles, images, and git files each
have one, and any other file gets a generic file icon. Set `icons` in
`~/.rho/clients/tui.toml`, or in `/config` → Display → Icons:

| Value | Icons |
| --- | --- |
| `auto` (default) | On in terminals that bundle Nerd Font symbols, so they draw whatever font you use: Ghostty, WezTerm 20220319 or later, kitty 0.36 or later, and Rho UI. Off inside tmux or screen, and in any other terminal |
| `nerd` | On outside minimal mode. Use it when your terminal font is a Nerd Font, or inside tmux in one of the terminals above |
| `plain` | Off |

`auto` asks the terminal its name and version with the XTVERSION query
(`CSI > q`) as Rho starts, which works over SSH too, and otherwise reads
`TERM_PROGRAM`. The icon is one cell wide and sits outside the link, followed
by a no-break space, so it wraps with its path. Drag-selecting in the
transcript copies the path without its icon, and transcript search reads
past it. [Minimal mode](#minimal-mode) draws no icons: an icon arriving once
a path check finishes would rewrap rows already written to scrollback.

## Copy

- `/copy` opens a tree-style picker of assistant outputs in the current
  conversation, grouped by user prompt. The latest output is selected initially.
  Use ↑/↓ or type to filter, preview the full text, then press Enter to copy.
  Esc closes without changing the clipboard or the conversation. The picker
  also works with `--no-save` and during a response, using the text available
  when it opened. Rho briefly shows how many characters were copied.
- Drag-select transcript text to copy it to the terminal clipboard. Rho briefly
  shows how many characters were copied.
- Code block, Mermaid, and math panel `COPY` actions sit in the top-right border
  and highlight on hover. For Mermaid and math, `COPY` always copies the
  **source**, not the rendered art.
- Click without drag does not copy. The code-block copy control is excluded
  from drag selection so a click on `COPY` does not grab neighboring text.

## Stream idle timeout

Provider streams that deliver no meaningful payload for **two minutes** are
treated as stale. Keep-alives such as SSE pings do not reset that timer. Rho can
then surface a stream-idle error and leave the stuck `working` state instead of
waiting forever.

Connection setup uses its own connect timeout. Non-streaming HTTP requests are
not bound by the two-minute stream idle rule.

## Display modes

`show_reasoning_output` controls whether reasoning text appears. It defaults to on. Rho keeps received reasoning text when it is hidden. Changing the setting from `/config` shows or hides reasoning through the current transcript, including earlier turns and the live response.

When reasoning is hidden, the TUI shows `Thinking...` until that phase finishes, then a `Thought for …` summary. When reasoning is shown, the same summary follows the reasoning block. Durations use a compact format such as `3.2s`, `2m 5s`, or `1h 2m`.

If a response interleaves answer text and reasoning, Rho keeps those segments in arrival order. Hidden reasoning leaves its `Thought for …` receipt between answer segments. Zen mode hides that receipt too. Toggling either setting does not merge or reorder stored segments.

`zen_mode`, under `/config` → **Display**, hides tool cards, reasoning blocks, and the `Thinking...` placeholder so the transcript shows message text. Each run of consecutive tool calls collapses into one dim summary row, such as `⋯ 3 tool calls`, so answer text written before and after tool use stays visibly separate. The [activity rail](/interactive-tui/activity) stays visible. Tools and reasoning still run. The status row displays `zen`. The setting applies immediately, including during the current turn.

Image thumbnails from `read_file` paint in supporting terminals. So do images
the assistant shows with a standalone `![alt](path)` line, where the path is
absolute, `~/`, `file://`, or relative to the session working directory. Images
inside prose, remote URLs, and paths that name another computer, such as
`\\server\share\plot.png`, render as alt text. Details:
[Documents and images](/tools-workspace/documents-and-images).

## Minimal mode

`rho --minimal`, or `minimal_mode = true` in `~/.rho/clients/tui.toml`, draws
the TUI on the terminal's main screen instead of the alternate screen. The
composer and status rows stay at the bottom. As transcript rows scroll off the
top, Rho writes them to the terminal's own scrollback, so the terminal's mouse
wheel, selection, and search reach them, and they stay after you exit. The
setting takes effect at the next launch. In `/config`, it is **Minimal mode**.

Your terminal now owns the history, so these TUI features are off in minimal
mode:

- In-app scrolling: `pageup`/`pagedown`, the message, top and bottom keys, and
  selecting cards do nothing, and the mouse wheel scrolls the terminal.
- Mouse capture: clicks reach the terminal, so card toggles and drag-to-copy
  inside the TUI do not work. Use the terminal's selection.
- [Find in the transcript](#find-in-the-transcript). Use your terminal's search.
- Inline images, which show as text instead.

Rows reach scrollback as they scroll off the top of the transcript. Live rows,
such as a running tool or the paragraph a reply is still writing, stay on
screen until they settle. Once a row is in scrollback, Rho cannot change it:
it keeps the width it was written at, and if a provider retry replaces a
partial reply, the partial rows stay above the retry. Settings that redraw
the transcript, such as zen mode or showing reasoning output, and expanding
a tool card with `ctrl+o`, change only the rows still on screen. While the
keyboard is on a [surface](/tools-workspace#surfaces), the TUI shows all of
it on screen, even rows already in scrollback; when you leave it, its final
state goes to scrollback again. When you resize the
window, a few rows may show twice in scrollback; Rho repeats rows rather than
risk losing any. Opening another session with `/new` or `/resume`, or a
daemon restart that replays the session, prints the header and transcript
again below the old ones.

## Exit

Leaving the TUI restores the prior shell view. In
[minimal mode](#minimal-mode), the end of the transcript stays on screen
instead. Session data stays on disk under
the [sessions](/sessions) layout. Export a transcript with `/export` or
`rho sessions export`.

## Related

- [Mermaid diagrams](/interactive-tui/mermaid)
- [Math rendering](/interactive-tui/math)
- [Attachments](/interactive-tui/attachments)
- [Interactive TUI](/interactive-tui) - shortcuts and commands
- [Keybindings example](/configuration/full-example)
