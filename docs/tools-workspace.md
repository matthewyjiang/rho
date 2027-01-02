---
title: Tools and workspace
---

Rho uses the current working directory as the workspace and as the base for relative file paths and shell commands. Start the [interactive TUI](/interactive-tui) or [automation command](/automation-cli) from the repository or directory you want Rho to use as its main work context.

File paths can point outside that directory with parent components such as `../` or with absolute paths. Read [Security and workspace boundaries](#security-and-workspace-boundaries) before you rely on permission modes as a sandbox.

```mermaid
flowchart TD
    cwd[Current working directory] --> ws[Workspace root]
    ws --> files[File tools]
    ws --> shell[Shell and process]
    ws --> web[Web tools]
    ws --> workflow[workflow tool]
    files --> policy[Permission mode and capability checks]
    shell --> policy
    web --> policy
```

## Built-in tools

Core workspace tools on every platform:

| Tool | Role |
| --- | --- |
| `list_dir` | List directory entries |
| `read_file` | Read text, documents, and images |
| `write` | Create or fully rewrite a file |
| `edit`, `apply_patch`, or `str_replace` | Edit files with the selected format |
| `grep` | Search file contents with a regex (in-process) |
| `glob` | List paths that match a glob (in-process) |

Rho exposes exactly one edit tool at a time. Select it with [`behavior.edit_tool`](/configuration#edit-tool) or `/config` > **Tools** > **Edit tool**. The default is `auto`, which picks the edit tool from the active provider's first-party harness where one is known (`apply_patch` for Codex, `str_replace` for Anthropic and SpaceXSI) and `str_replace` otherwise. See [Edit tool](/configuration#edit-tool) for the full catalog and pin options.

Additional tools:

| Tool | Role |
| --- | --- |
| `bash` / `powershell` | Native shell for the current platform (supports [command extensions](/integrations/extensions)) |
| `process` | Start, poll, or stop a managed background shell process |
| `web_search` | Hosted provider search when available, otherwise the configured backup |
| `fetch_content` | Fetch pages, GitHub URLs, local files, PDFs, and video targets |
| `get_search_content` | Retrieve stored content from a prior web tool call |
| `navigate` and the other [browser tools](#browser) | Load, read, and screenshot pages in a headless browser the daemon runs |
| `workflow` | Validate, freeze, run, inspect, cancel, or resume a durable workflow |
| `skill` | Load a skill into the session |
| `rho` | Read-only harness diagnostics, including saved settings (`settings`), live session config (`config`), and an agent definition check (`agents`) |
| `todo` | Replace or change the session task checklist shown in the transcript and `/todo` |
| `sessions` | Search and read prior session evidence without resuming it |
| `ui` | Show the user a form, a choice, or a result card, in a client that draws [surfaces](#surfaces) |
| `watch_pull_request` / `unwatch_pull_request` | Watch a GitHub [pull request](#pull-requests) so the daemon wakes the session when it changes, or stop |
| `link_pull_request` / `unlink_pull_request` | Link a [pull request](#pull-requests) to the session without watching it, or remove the link |
| `list_session_pull_requests` | List the session's linked [pull requests](#pull-requests) with rho's last read of each |
| `read_pull_request` | Read any [pull request](#pull-requests) your sign-in can, as it is now, without linking it |
| `request_secret` | Ask the user for a [secret](#secrets), such as an API key, that the session's commands get as an environment variable the agent never sees |
| `report_to_starter` | Report done, needs a decision, or blocked to the session that started this one, for a session started as an agent with `starter_hears: reports` ([details](/daemon#sessions-other-sessions-start)) |
| `advisor` | Second-model review when [advisor mode](/configuration/advisor-mode) is on |
| `exit_plan_mode` | Present a markdown plan for approval and [hand off to execution](/configuration/permissions#plan-execute-handoff) in interactive Plan mode |

The `bash` tool and the [inline shell](/inline-shell) (bash or zsh) run a login shell (`-lc`), so `~/.profile` installs (cargo, nvm, pyenv) are available. Login init on Debian/Ubuntu (`/etc/profile`) and macOS (`path_helper`) resets or reorders `PATH` before user dotfiles run, so Rho re-prepends the `PATH` it inherited from the launching terminal after login init. Tools activated only in `~/.zshrc` or `~/.bashrc` (mise, nix, direnv, conda) keep working, with the parent entries taking precedence. The child sees the parent value as `RHO_PARENT_PATH`. In a daemon session, the parent `PATH` is the one its client sent: Rho UI and the mobile app send the machine's login `PATH`, which only login files build, so a tool set up only in `~/.zshrc` or `~/.bashrc` is missing there, as it is over ssh.

On macOS and Linux, the commands agents run with `bash`, `process`, in [workflows](/workflows) and in a [bot channel](/bot#commands) have a lower CPU priority than Rho (a niceness 10 higher), so that it still answers while they want more CPU than there is. When the CPU is short they also give way to other programs on the machine, so a build next to something busy takes longer than it does in your own terminal.

Prefer `grep` and `glob` over shell search for workspace inspection. Both honor `.gitignore`, skip hidden files by default, never follow symlinks, and request read access only, so workspace-scoped searches work in every permission mode including `plan`. Agent shell commands can use the [RTK extension](/integrations/rtk) to shorten output for the model.

See [Built-in skills](/skills#built-in-skills) for the full list. `rho-extension-authoring` writes and checks [command extensions](/integrations/extensions) but leaves approval to you. The agent creator powers `/agents create` and `/create-agent`, and `rho-init` powers `/init`; both are hidden from automatic model invocation. The `rho` tool documents its read-only diagnostics actions in its input schema. Custom skills live under `~/.rho/skills/<name>/SKILL.md`, `~/.agents/skills/<name>/SKILL.md`, or `<project-root>/.agents/skills/<name>/SKILL.md`. Rho reads frontmatter for discovery; the `skill` tool loads only the body after it. Set `disable-model-invocation: true` in a skill's frontmatter to keep it available only to a person, through `$<name>` or the TUI's `/skill:<name>`.

## Task checklists

`todo` replaces the whole checklist with `{"todos":[{"content":"Implement the change","status":"in_progress"}]}`, or changes single items and keeps the rest with `update`, `add`, or both: `{"update":[{"item":"Implement","status":"completed"}],"add":[{"content":"Open the pull request","status":"pending"}]}`. Each item has non-empty content and a status of `pending`, `in_progress`, or `completed`. In `update`, `item` is an item's content or a beginning of it that no other item has, and the status `removed` takes the item off the list. If an item matches nothing or several items, the call changes nothing and fails with the items it could be, each with its status. Lists accept at most 50 items, and any number of them may be in progress for parallel work; an empty list clears the checklist. Use it for work with three or more steps rather than trivial single-step tasks.

The interactive card uses the theme’s amber header accent and shows ✓ completed, ▸ in progress, and ○ pending items. A call that changes single items shows the whole checklist too, once it finishes. Collapsed cards follow the normal tool-output row budget; press Ctrl+O to expand and see every item. Open `/todo` to see the latest checklist without finding its card in the transcript. The overlay updates while the agent works, highlights the current item, and scrolls independently of the conversation.

Successful updates change the session's checklist, including updates made inside `codemode`. The exact checklist survives compaction and session resume. The model sees the list in its own `todo` calls; Rho does not resend it on every request, which keeps the request prefix stable for provider prompt caching. When the calls a compaction keeps no longer amount to the latest list, because it removed some or an update ran inside `codemode`, Rho restates the list once at the end of the compacted history, replacing any earlier restatement. This restatement is host context containing agent-reported state, never a human instruction or permission grant. Window sizing counts the final replacement, not both the old restatement and its replacement. If the compacted history leaves no room in a known context window, Rho skips the restatement and keeps the list in `/todo` and storage. Starting a new session clears it. The checklist records agent-reported progress, not independent verification that a task is done.

The tool is available by default, including delegated roles and Plan mode. It changes session state rather than workspace files and needs no permission approval. Agent tool allowlists can include `todo` explicitly.

## Security and workspace boundaries

Tools run with the current user's permissions. File tools can resolve any path the user can access, including paths outside the workspace, and shell commands can do the same. Checked permission modes still authorize those paths: workspace-scoped reads, the user's global `~/.rho/AGENTS.md`, user skill trees, and user agent definitions are free, while other reads outside the workspace ask first (`auto`, `allow_edits`, `supervised`) or are denied (`plan`).

```mermaid
flowchart LR
    bypass[bypass: allow all] --> cap[Capability request]
    auto[auto: classifier] --> cap
    allowEdits[allow_edits: tracked edits] --> cap
    plan[plan: deny write, process, outside reads] --> cap
    supervised[supervised: ask] --> cap
    cap --> os[OS user permissions still apply]
```

The default `bypass` [permission mode](/configuration/permissions) allows this behavior. `auto` uses the same write, process, and outside-read gate as `allow_edits`; a configured classifier model approves or denies only the requests that gate does not allow. `allow_edits` allows in-workspace writes to git-tracked, non-symlink files and later writes to a path already allowed this session. Untracked and gitignored paths, writes outside the workspace, process execution, and other reads outside the workspace still ask first. `plan` denies file writes, process execution, and those other outside reads, while `supervised` asks for interactive confirmation before writes and process execution. Supervised and Allow edits runs without an approval UI and headless Auto runs without a classifier model fail closed. Shell (`bash`) and `claude-cli` subprocesses have their own filesystem view; the path-scoped read gate covers declared file-tool capabilities, not those children.

Permission modes are policy checks at Rho's tool-capability boundary, not an operating-system sandbox. They do not reduce the permissions of the Rho process itself, and they depend on tools correctly declaring and authorizing capabilities. The SDK still scopes file access by default; embedded hosts must opt into broader access when they build a `Workspace`. Run Rho only in workspaces where you are comfortable with the selected mode and these limits.

For session storage separate from the workspace, see [sessions](/sessions). For output-size settings, see [configuration](/configuration#tool-output-limit).

## Additional workspace directories

Add another directory to the workspace scope with `--add-dir <path>` at launch (repeatable, also works with `rho run` and `rho acp`) or `/add-dir <path>` in the [interactive TUI](/interactive-tui#commands). Relative paths resolve against the current directory and `~` expands to home; the path must be an existing directory. A directory already inside the workspace or inside another added directory is reported as already in scope. ACP hosts add their extra workspace roots the same way; see [ACP workspace roots](/integrations/acp/reference#workspace-roots).

In checked [permission modes](/configuration/permissions), reads under an added directory are free in every mode, including `plan`. `auto` and `allow_edits` also allow writes to git-tracked files there, the same as in the main workspace; `supervised` asks before those writes and `plan` denies them. On Windows, adding a folder on a network share is also how these modes [reach it](/configuration/permissions). Each added directory also loads its own `AGENTS.md` chain, from its git root down to the directory. `/add-dir` tells the running session about the directory and any new instruction files without rebuilding the system prompt.

`/remove-dir <path>` takes an added directory out again, also one that is gone from the disk. The running session is told that it, and the instruction files only it brought, no longer apply. Files stay where they are.

Added directories belong to the session. They are saved with it and restored by `/resume` and cross-session tree selection; a saved directory that no longer exists is skipped with a notice. `/new` keeps only the directories passed with `--add-dir`. Delegated agents and side chats inherit the session's added directories. `/info` lists them under **Workspace**.

## File edits and writes

Rho supports two edit formats and registers only the selected tool:

- `apply_patch` applies Codex-style add, delete, update, and move sections across one or more files. Paths may be absolute or relative to the working directory, including `..` where workspace policy permits it. The selected permission mode governs access to every affected path, including both ends of a move, before any file is changed. In `bypass`, absolute paths outside the workspace are allowed. `Add File` targets must not exist.
- `str_replace` replaces an exact string in one existing file, with an optional `replace_all` flag.

Use `write` for a complete create-or-replace operation. It refuses to replace a file that changed since the agent last read or wrote it, so what you or another agent saved since then stays. A file the agent never read or wrote is replaced without a check; see [Files that changed](/tools-workspace/edit-format#files-that-changed). A successful edit shows the agent the changed lines, and a `write` its line count; unified diffs stay in tool metadata for UI cards. See [Reads and results](/tools-workspace/edit-format#reads-and-results). In the interactive TUI, added and removed lines wash toward the theme's green/red when RGB is available. Unhighlighted tokens sit on that wash, or use the add/remove color if there is no wash. Signs stay theme-colored, syntax roles keep their colors, and diff headers use the accent color.

Details: [Edit formats](/tools-workspace/edit-format).

## Search tools

`grep` and `glob` run in-process, honor ignore rules, and stay read-only so workspace-scoped searches work in every permission mode including `plan`.

Details: [Search tools](/tools-workspace/search).

## Documents and images

`read_file` and `fetch_content` extract text-layer PDFs and Office docs under strict size limits, and can show bounded image thumbnails in supporting terminals.

Details: [Documents and images](/tools-workspace/documents-and-images).

## Web access and related tools

Web tools store large bodies by `responseId`, refuse private destinations by default, and add provider amenities such as SpaceXSI `x_search` and `image_generation` when relevant.

Details: [Web access and related tools](/tools-workspace/web-access).

## Browser

A daemon session's agent can drive a headless browser: `navigate` loads a page, `read_page` returns its accessibility tree with element references, and `screenshot` shows it. The daemon starts the browser on first use, gives each session a browser context of its own, and closes it once nothing has used it for a while.

Details: [Browser](/tools-workspace/browser).

## Surfaces

Don't use a form for passwords, tokens or keys. Rho refuses new `TextField` components with `variant="obscured"`, including in updates. Older forms still work, but the bullets only hide what you type on screen. See [Secrets](#secrets).

The `ui` tool lets the model show the user a small interface in the transcript, such as a confirmation, a form, or a result card, and read what the user does on it. The model writes the surface in [A2UI](https://a2ui.org) Express, a compact notation for A2UI v1.0. The daemon compiles the block, checks it against the basic and Rho catalogs and the surfaces the session already has, and sends the resulting A2UI messages to the session's clients. A block that does not compile or check is the call's error, with its line and column, so the model corrects it in the same turn.

| Argument | Meaning |
| --- | --- |
| `express` | The Express block, up to 64 KiB. A block that assigns `root` creates a surface; one that does not updates a surface that exists. |
| `surface` | The block's default surface: the id to create or update. Without it, a new surface gets an id, which the result returns as `surfaceId`. |
| `wait` | Return the user's next action on the surface instead of returning at once. Refused while no client that draws surfaces follows the session, and in the [bot's Rho chat](/bot#your-rho-chat). |

One call shows or updates one surface, called directly or from a [`codemode`](/tools-workspace/codemode) script, which can show several. A component that an update leaves out of the tree under `root` is removed, and the result's `removed` names it, without the ones inside it, unless the call waits. What the user typed or opened elsewhere on the surface stays. To put it back, an update has to define it again with its parts; naming it alone is an error. A component the call itself defines but leaves out is the call's error. An action the user takes after the call returned reaches the model as a message at its turn's next boundary; an idle session starts a turn for it when its client asked for [`idle_wake: turn`](/protocol#a-session-s-setup), and otherwise gets it with the next prompt.

The transcript says what you answered, on one line: `Which token store? File`, or `4 answers: File, UTC, Merge, Keep` for several, and for several actions that reach the model together. Open the row to read each question with its answer. The question is the title of the `Collapsible` around the control, or else the control's label. A control with no value is left out, and a value the agent filled in counts once you send it. A password field shows only that it was filled in; the model still gets its value when the button sends it. The row keeps these words when the agent changes or removes the item later. An action that a waiting call returns is that call's result and gets no row.

The notation is long, so the tool's description leaves it out: the model reads it once from a `ui` call with `notation: true`, which shows nothing. An agent on [another runtime](/daemon#external-agent-sessions) that gets `ui` reads it the same way. The error of a block that does not compile says how to get it. Only a daemon session whose client asked for surfaces when it opened the session has the tool, and the bot's Rho chat. Rho's terminal UI draws them ([below](#surfaces-in-the-terminal-ui)). `rho run`, `rho attach`, the ACP server, sessions an agent starts, and subagents do not have the tool yet. Writing a client that draws them: [Protocol](/protocol#surfaces).

`Collapsible` expands in place, so you can read an item's details without losing the list. Its title is text, not a button. Its actions work whether the item is open or closed. Use `Modal` for a separate step. Rho supplies the catalog IDs.

```text
root = Collapsible("Merge **#482**?", Text("All checks passed."), icon="help", actions=[merge, hold], waits=true)
merge = Button(Text("Merge"), "primary", Event("merge"))
hold = Button(Text("Hold"), action=Event("hold"))
```

`open=true` starts it expanded. After that the reader decides, even across updates, until the component is out of reach from `root` after a call. Template rows have no individual IDs, so changing their list resets their state. `waits=true` marks an item that needs an answer or action, not finished work. Both default to false.

A question left on a surface after the turn ended would be easy to miss, so the agent marks the part that asks, a `Collapsible`, with `waits`. The daemon counts the marked parts on the session's job, which every client can show ([Protocol](/protocol#what-waits-on-a-session-s-surfaces)): Rho's terminal UI says that the session [needs you](/interactive-tui/activity#other-sessions). The daemon also sends a [push notification](/push#what-waits-on-a-surface) for new ones. The call's result says how many wait on its surface, as `waiting`, unless the call waits for the answer itself. A part keeps its identity through its component id, so an update that writes the same question again should keep that id.

### Surfaces in the terminal UI

The terminal UI centers a surface in the transcript under the card of the `ui` call that showed it. The rounded frame fills the available width up to 80 columns. The key hints line up with its left edge. The frame takes the accent color while the surface has the keyboard.

The surface stays there and stays usable after the call returns. A later call that updates the surface moves it under that call's card, and a deleted surface leaves its card alone. Zen mode keeps surfaces, and they are never truncated; a [long list](#long-lists) shows part of its rows at a time.

A call that waits for you gives its surface the keyboard, unless you are typing in the composer or a picker is open. When all the parts that need you are out of sight, `Needs you · Alt+U` points to the next one. Press `Alt+U` to reveal it, then press again to visit the others in conversation order. If nothing in the latest surface needs you, it comes after them. The next press wraps back to the first.

The line under the surface names the keys that apply. The control that has the keyboard has its label underlined and `›` before it. A button there is filled instead, and the title of a `Collapsible` is bold and underlined.

| Key | Action |
| --- | --- |
| `Alt+U` | Go to the next part that needs you, then the latest surface. If nothing waits, go straight to the latest surface. A key you bound to something else in `[keybindings]` keeps that binding |
| `Tab` / `Down`, `Shift+Tab` / `Up` | Move to the next or previous control |
| `Enter` / `Space` | Press a button, toggle a checkbox or a choice (again on the chosen one takes it back), open or close a modal or a `Collapsible`, or start editing a field |
| `Left` / `Right` | Move a slider or switch tabs; on other controls, move to the previous or next one |
| `Enter` / `Esc` while editing | Stop editing the field. `Tab` and `Shift+Tab` stop and move on |
| `Esc` | Return the keyboard to the composer, or clear a [search](#long-lists) first. In the composer, press `Esc` twice more to stop the turn |

Typing on a focused field starts editing it, and a paste goes into the field being edited. While a surface has the keyboard, keys it does not use never edit the composer's draft: only `Ctrl+C` and the chords that act on the app rather than the draft (search transcript, jump to bottom, toggle tool output, cycle streaming mode, cycle permission mode, open background work, cycle pinned model) go on to the rest of the TUI. Edits go to the surface's data model as you type, so its checks update at once and a button sends the values you entered. A check that fails shows its message under the control. For an empty required field, the message starts as a hint and becomes an error when you edit or leave the field. A button whose own check fails is disabled from the start. If it repeats the same required check and message, the message appears once, under the field. In a multiline field the newline key (`insert_newline`, `Ctrl+J` by default) adds a line.

What you entered and haven't sent is there again when you come back from another session, after a daemon restart, and after you quit. A value stops being kept when a button's event carried it and the session took the event, when the agent sets it or makes the surface again, or when nothing on the surface shows it any more. In a list whose rows come from data, any change the agent makes to that data drops what you entered in its rows. The terminal skips obscured fields when saving drafts. On a surface with more than 2,000 components nothing is kept, and Rho says so when you enter something there.

Pressing a button whose action is an event sends it to the session and returns the keyboard to the composer. A waiting `ui` call returns the action; otherwise an idle session starts a turn to read it. A button that opens a link does not start a browser: the terminal UI prints the link as a notice.

After the session accepts an answer, `✓` marks the button you pressed. Its section's buttons lock until that section changes or the turn ends. Outside a section, buttons with the same parent lock until the surface changes or the turn ends. Choices, checkboxes and other input among a `Collapsible`'s actions lock too when the button's event names their values in its context or message: they turn dim until that item changes or the turn ends. `sendDataModel` alone locks none, since it sends every value with every button. In a list whose rows come from data, when the agent changes any row, the choices of all rows unlock. If you go to another session and come back during that turn, a sent choice is open again and shows what the agent last set there. An item you had not answered stays open. Updates keep the keyboard on the same control. If it disappears, Enter cannot answer the item that took its place. A key you still hold after an answer does not send the composer's draft.

#### Long lists

A vertical `List` of 20 rows or more gets a search above its rows, with their number. The agent writes the same `List` as for a short one, and dividers between rows don't count. Below the search, the list shows about ten lines of rows and follows the keyboard; `↑ 12 more` and `↓ 60 more` count the rows outside.

- Typing on the search shows the rows that contain every word you type, in any order and in upper or lower case. It covers texts, titles, button labels, tab titles and media descriptions, and closed content too. A row can therefore match by a word in its closed details; it stays closed.
- `Tab`, `Down` or `Enter` goes on to the first match. `Esc` on the search clears it, and a second `Esc` leaves the surface.
- A hidden row keeps what you opened or answered in it. The search is never sent to the agent, and it stays while the agent updates the surface.

A list gets no search if any of its rows holds an input, such as a `ChoicePicker`, a `CheckBox` or a `TextField`, even in closed content: the search could hide a question that is still open. Such a list shows all its rows.

The terminal draws these components:

| Component | Drawn as |
| --- | --- |
| `Text` | Markdown, as in an assistant reply. Headings are bold. Captions use quieter text |
| `Row`, `Column`, `List` | Rows and horizontal lists put children side by side and stack them if they get too narrow. A row uses `justify` for spacing and `align` for vertical alignment. Children with `weight` share the remaining width. Columns and vertical lists use `align` horizontally and leave a blank line between groups. A vertical `List` of 20 rows or more has a [search](#long-lists) |
| `Card` | A card at the root uses the surface frame. Cards inside the surface have a dim border, with no further border around cards nested inside them. A line of bold text that opens a card is its title |
| `Button` | `[ Label ]`, and `[[Label]]` in the accent color for a primary button. A borderless button is its label underlined. Only the button the keyboard is on is filled |
| `CheckBox` | `■ label` when checked, `□ label` when not |
| `TextField` | A bold label above the value. The field uses the available width, up to 72 columns in the surface frame. Long text wraps at words. A placeholder is italic and an obscured value shows as bullets |
| `DateTimeInput` | A field that takes ISO 8601 text, such as `2026-01-31` or `2026-01-31T09:30`, and keeps anything else out of the data model |
| `ChoicePicker` | `●` or `○` for a single choice and `■` or `□` for multiple choices. Options appear one per line or as chips that wrap to the next line. The `filterable` option is ignored |
| `Slider` | The label and current value above a track with both limits, such as `1 ━━━●──── 10` |
| `Tabs` | A heavy rule marks the active tab, even when the tab bar wraps. The tab's content follows |
| `Modal` | `▸ label` when closed, `▾ label` with the content indented below it when open |
| `Collapsible` | Enter or Space on `▸ title` expands the content below it. Tab visits its actions, then its content if open. The actions of all items in a column form one block at the right edge, equally wide on every row whatever stands between the items, and the actions of an item share it equally. A checkbox counts as one action, and so does each option of a `ChoicePicker` shown as chips without a label. Only a chosen one is filled there. Actions fill the width below the titles where the block would leave the titles too little room, and an item whose actions need more room than the block may take has them below its title |
| `Icon` | A terminal glyph, or `◆` for a name without one |
| `Divider` | A horizontal rule, or a vertical rule between items in a row |
| `Image`, `Video`, `AudioPlayer` | The kind of media and its description, then the full URL on a separate line |

A surface is not operated with the mouse. A field edits as one run of text: the arrow keys move the caret along it, and `Up` and `Down` leave the field.

## Pull requests

A daemon session's agent can link pull requests to its session and have the daemon watch them, on GitHub and on any forge you set up in [`[forges]`](/configuration#source-control-forges), instead of polling with `sleep` or `gh pr checks --watch`. Every tool but `list_session_pull_requests` takes `pull_request`: a URL, `owner/name#12`, `#12` in the workspace's `origin` repository, or a link or id that a forge adapter [resolves](/integrations/forge-adapters#links-and-references).

`watch_pull_request` links the pull request, reads it once, and returns that read as the baseline: its head, its checks, whether it conflicts, and how many comments it has. The agent handles the baseline and ends its turn. The daemon then wakes the session when checks fail, when the required checks pass (all checks when none is required) and no GitHub Actions workflow still has jobs to start, on new comments or reviews by other people, on a merge conflict, and once when the pull request merges or closes. The watch stays on until `unwatch_pull_request`, `unlink_pull_request`, or the merge or close. Text quoted from comments and reviews reaches the model as information from other people, not as instructions.

`watch_pull_request` refuses, naming the cause, when the pull request already merged or closed, when `gh` is missing or not signed in to the host on the daemon's machine, when the account's GitHub API budget is at the daemon's floor, when the host's [forge adapter](/integrations/forge-adapters) can't read the pull request, and past 25 watched pull requests in one session.

`read_pull_request` reads any pull request your sign-in can, as it is now, and links nothing: draft or ready, checks, conflicts, reviews and comments. It leaves out resolved threads and what not everyone who can read the page sees, such as review comments you haven't sent yet. In a [channel of your bot](/bot#pull-requests) it reads only those of the projects shared there.

In a session that can watch pull requests, `watch_pull_request` and `unwatch_pull_request` are in the model's context from the start. The model calls the others through [`codemode`](/tools-workspace/codemode); the system prompt names them. Every session the daemon runs has them, except those whose agent leaves them out, and a [channel of your bot](/bot#pull-requests) can only watch and read; only sessions whose client takes daemon turns (`idle_wake: turn`), or that report to the session that started them, have `watch_pull_request`. The others call `unwatch_pull_request` through `codemode`, to end a watch from before. A [Claude Code session](/daemon#external-agent-sessions) calls its pull request tools directly and has no `read_pull_request`. Polling, budgets, and where the daemon keeps the links: [Daemon](/daemon#pull-requests).

## Secrets

Never enter a secret on a [surface](#surfaces), even if the field shows bullets. Submitted values reach the model and are saved in the session file. Use the masked `request_secret` prompt instead. If your session doesn't offer it, set up the secret outside the conversation.

When the agent needs a secret, such as an API key or a token, it calls `request_secret` with the environment variable to give it as and a short reason. Your client shows a masked prompt naming the variable, what gets it, and the reason; Enter gives what you typed, Esc declines. A secret has at least 8 characters, since every occurrence of a shorter one in tool output would be masked too. The agent learns only whether you gave it, and an answer that arrives after the turn that asked ended is refused.

The value reaches the commands the session runs, and nothing else:

- **Commands get it as `$NAME` until the turn ends.** The agent refers to the variable and never sees the value. Every command, background process, and delegated Rho agent the session starts before the turn ends gets it; processes started later do not, nor do [workflow](/workflows) runs, which outlive the turn. To keep a secret, the agent pipes it to a store during that turn, such as `printf %s "$EXA_API_KEY" | rho mcp secret set exa EXA_API_KEY` for an [MCP server](/integrations/mcp#stored-secrets).
- **Tool output masks it.** Wherever a command or tool echoes the value, in a result, its live output, or a background process's notification, the agent and the transcript see `[secret NAME]` instead, for as long as the daemon has the session loaded. Masking keeps the value out by accident, not from an agent set on reading it: output a tool already cut, such as a streamed tail, can show part of it.
- **Nothing stores it.** The value lives in the daemon's memory only: never in the session's file, its events, hooks, or logs. Other sessions, mesh peers, and Claude Code or Antigravity agents never get it.

A command can still send the value anywhere it could send any other variable, so read what the agent runs with it as you would with a key you pasted into your own shell. Only a person answers the prompt. The tool is in sessions whose client shows the masked prompt and questions, such as the TUI; in an ACP, `rho run`, or delegated session it is absent. The model calls it through [`codemode`](/tools-workspace/codemode); the system prompt names it under "More tools". Protocol: [`session_secret_asks`](/protocol#a-session-s-setup).

## Background processes

The `process` tool starts, polls, and stops managed background shell commands owned by the current Rho instance only.

Details: [Background processes](/tools-workspace/background-processes).

## Triggers

The `trigger` tool has Rho send a prompt to the session every so often, at a time of day, or when a command prints something new, such as when CI fails. The model calls it through [`codemode`](/tools-workspace/codemode). Only a session whose turns the daemon may start (`idle_wake: turn`), as in Rho's terminal UI, has it.

Details: [Triggers](/tools-workspace/triggers).

## Codemode

`codemode` composes native and MCP tools in a Starlark script under the same permissions and approvals as direct calls. `[codemode] mode` chooses whether native tools stay declared alongside it.

Details: [Codemode](/tools-workspace/codemode).
