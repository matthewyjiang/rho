---
title: Interactive TUI
---

Run `rho` in a terminal to start an interactive coding session in the current directory.

```bash
rho
```

Rho uses the current directory as its [workspace](/tools-workspace). Tool access follows [tools and workspace](/tools-workspace#security-and-workspace-boundaries).

The session runs in the [daemon](/daemon#daemon-backed-tui), so a turn keeps going after you quit the TUI. `rho --resume` picks it up again. `--config` is refused. Set `RHO_HOME` to use another config.

```mermaid
flowchart TD
    start[rho in project root] --> prompt[Type a prompt]
    prompt --> run[Model and tool loop]
    run --> steer[enter steers]
    run --> abort[Esc twice stops the turn]
    run --> done[Idle again]
    steer --> run
    abort --> done
    done --> prompt
```

## Start a session

Open a project and run Rho from the repository root:

```bash
cd path/to/project
rho
```

To open the same session with the first prompt already sent:

```bash
rho --prompt "summarize this repository"
```

This is still the interactive TUI. Use [`rho run`](/automation-cli) when you want one answer and then exit. If you are not signed in yet, the text stays in the composer until you finish login and press enter.

Rho streams the assistant response as it works. Tool use appears inline so you can see commands, file reads, and edits as they happen. For persisted history and resume behavior, see [sessions](/sessions).

On first launch, sign in and choose a model. If the provider returns no models or Rho can't load them, **Try again** asks only that provider for its list. **Use another provider** goes back to sign-in. If your key can run models but can't list them, choose **Enter a model name** and type the exact model ID, without the provider prefix. Rho can't verify it. Manual entry is for a new session without a configured model or a usable list. **Skip for now** leaves the model unset. Later, use `/refresh-models` to refresh all signed-in providers, then `/model` to choose one.

If you need auth or a model first, use `/login` and `/model`, or follow [getting started](/getting-started).

## Everyday controls

### Send a prompt

Type a request and press `enter` to send it. The composer wraps at word boundaries where possible and keeps Unicode grapheme clusters (including emoji sequences and combining marks) together, using their rendered column width. Slash commands, pickers, and the inline shell stay available while MCP servers connect. A model prompt waits until those servers finish connecting or time out; Rho holds the turn and starts it for you once they settle, so you do not press `enter` twice. Press `esc` to take a held prompt back into the composer before it starts.

```text
summarize this repository
```

```text
add tests for the config parser
```

```text
find where the TUI handles paste events
```

Use a multiline prompt when you need to paste or write a longer request. Type `@` to open a workspace file picker, fuzzy-search paths, then press `tab` or `enter` to insert an `@path` reference. You can also double-click a path to insert it. The picker follows `.gitignore`, `.ignore`, and global Git ignore rules while still showing hidden workspace files that are not ignored.

### Interrupt, steer, reset, or quit

- Press `Esc` twice within two seconds to stop the current response without closing Rho. The first press shows “Press Escape again to stop” in the status line. The provider request and active tool receive the same cancellation signal, and partial assistant output remains in the session. Every steer the model has not read comes back to the message box with its attachments, above what you typed since, also those sent from another terminal or app. With none, the first [queued message](#queue-messages) does when the message box is empty. The others wait for your next message.
- Press `enter` while Rho is working to steer the run. Rho finishes every tool call from the current assistant turn, adds their results to context, then inserts the steering message before the next model request. Once applied, that text appears in the transcript as a user message. Until then the [daemon](/daemon#queued-messages) keeps it with the session: quitting, opening another session or a daemon restart doesn't lose it, except in a `--no-save` session, which ends with its daemon. Every terminal and app that shows the session lists it. If the turn completes first, or is a `/compact`, it runs as the next message; if the turn fails, it waits for your next message. A steer carries the images and files you attached during the run ([attachments](/interactive-tui/attachments)).
- Press `alt-enter` while Rho is working to [queue a message](#queue-messages) that starts after the current turn, instead of steering the live run. `ctrl-enter` does the same thing for terminals that bind `alt-enter` to fullscreen.
- Press `ctrl-r` to reset the conversation history. The next message starts a new [session](/sessions).
- Press `ctrl-c` to clear the current input line.
- Press `ctrl-c` twice to quit.

### Queue messages

A message you queue with `alt-enter` during a turn waits in the [daemon](/daemon#queued-messages) and gets a turn of its own, in order. It runs with the terminal closed too, and every terminal and app that shows the session lists the same messages above the message box, with who sent one when it wasn't you.

After a turn that completed, the next message starts by itself. After you stop a turn that read all you sent it, the first message goes into the message box, if that is empty: press `enter` to go on with it, or clear it and send something else. The others stay in the list under `Waiting for your next message`: what you send next runs first, and the rest follow. When you had something in the message box, or another session sent the first message, that one stays in the list too. So do all of them after a turn that failed or that you stopped from another terminal or app; `alt-up` then takes the first one you sent.

`alt-up` takes a message back into the message box to edit, above anything you typed there. `Alt+Q` moves to the list to pick another one or remove it. A message another session sent can only be removed. A long paste comes back in full. When Rho can't run the first message, the line above the list says why.

A `!` command can't be queued; `enter` runs it during the turn.

### Keyboard shortcuts

Most editing keys work the way they do in a normal terminal input. Run `/help` for a searchable overlay of the same shortcuts. Single-line fields in login, configuration, and agent-editing overlays scroll horizontally to keep the insertion point visible, including when you move with Home, End, or the arrow keys. Moving within the visible text keeps the window steady so you can inspect both sides of the insertion point. Secret fields stay masked while scrolling.

| Key | Action |
| --- | --- |
| `Esc` | Close the command palette if open. In the message box, press twice to stop the turn |
| `/` at start | Open the command palette |
| `/help` | Open the keyboard shortcuts overlay |
| `@` | Open workspace file path autocomplete |
| `$` | Open skill autocomplete. Sending the prompt loads every mentioned [skill](/skills#load-a-skill-yourself) first |
| `up` / `down` | Re-enter previous prompts from this and earlier sessions, or select a command or file while a picker is open |
| `tab` | Complete the selected command, skill, or file path, or complete a workspace path in shell mode. When the empty message box suggests your next message in gray, put it in the box to edit or send; the suggestion is never sent by itself |
| `shift-tab` | Cycle the active model's reasoning levels and save the choice |
| `ctrl-p` | Cycle to the next pinned model. `ctrl-shift-p` cycles backward on terminals that report it. Does nothing when no models are pinned |
| `Ctrl+T` / `Alt+J` | Toggle the left or right [side panel](#side-panels), also during a turn. Configurable as `toggle_left_panel` and `toggle_right_panel` |
| `Alt+M` | Cycle permission modes until Rho exits (not saved); during a turn, queue the next mode. Skips Auto without a classifier; configurable as `cycle_permission_mode` |
| `Alt+U` | Go to the next part that needs you, then the latest [surface](/tools-workspace#surfaces-in-the-terminal-ui). If none do, go straight to the latest. `tab` and the arrow keys move between controls, `enter` or `space` operates one, and `esc` returns to the composer. What you entered there and haven't sent [comes back](/tools-workspace#surfaces-in-the-terminal-ui) after another session or a restart |
| `Alt+S` | Cycle output streaming for this TUI, without saving: live → paragraph → off → live. Works during a turn; configurable as `cycle_streaming_mode` |
| `Alt+-` / `Alt+=` | Make the focused side panel narrower or wider. Configurable as `narrow_panel` and `widen_panel` |
| `enter` | Send a prompt, run a selected slash command, or steer after the current assistant turn while a response is running |
| `alt-enter` | [Queue](#queue-messages) the composer contents as a message that runs after the current turn; while idle, insert a newline. A [command](#commands) is never queued. `ctrl-enter` always works as a fallback for terminals that bind `alt-enter` to fullscreen (Windows Terminal, Windows Alacritty, WezTerm). Configurable as `queue_prompt` |
| `shift-enter` / `ctrl-j` | Insert a newline. `ctrl-j` is configurable as `insert_newline` |
| `alt-up` | Take a steer or [queued message](#queue-messages) back into the composer, above what it holds: the latest, or the first of those that wait for your next message |
| `Alt+Q` | Move to the list of steers and [queued messages](#queue-messages): `up` and `down` select, `enter` edits, `delete` removes, and `esc` returns. Configurable as `manage_pending_input` |
| `ctrl-r` | Search previous prompts, newest first. Type to filter, then `enter` recalls the prompt into the composer; `down` steps forward and back to your draft. Configurable as `search_prompt_history`. Start a new session with `/new`; `reset_conversation` has no default key |
| `ctrl-f` | Find text in the transcript. See [Find in the transcript](/interactive-tui/transcript#find-in-the-transcript). Configurable as `search_transcript` |
| `ctrl-o` | Expand or collapse the latest tool output that is cut short. Configurable as `toggle_tool_output` |
| `pageup` / `pagedown` | Scroll the transcript viewport |
| `ctrl-g` | Open the current composer text in a non-empty `$VISUAL`, else `$EDITOR` |
| `alt-pageup` / `alt-pagedown` | Go to the previous or next message you sent. Configurable as `previous_message` and `next_message` |
| `ctrl-home` / `ctrl-end` | Go to the top of the transcript, or back to the bottom. Configurable as `jump_to_top` and `jump_to_bottom` |
| `alt-o` | Move the keyboard to the tool cards and code blocks. See [Cards from the keyboard](/interactive-tui/transcript#cards-from-the-keyboard). Configurable as `select_card` |
| mouse wheel | Scroll the transcript viewport |
| left-click and drag | Select transcript text and copy it on release |
| right-click | Paste clipboard text into the composer |
| code block `COPY` | Copy the full code block contents |
| `ctrl-v` / `alt-v` | Paste a clipboard image. `ctrl-v` is configurable as `paste_image` |
| `ctrl-c` | Clear input, then quit if pressed again |
| `ctrl-z` | Undo the last composer edit. Typing undoes a word at a time, and a run of `backspace` or `delete` undoes together. Configurable as `undo` |
| `ctrl-shift-z` | Redo the last undone edit, on terminals that report it. A new edit clears the redo history. Configurable as `redo` |

See [Mouse](#mouse) for clicking pickers, prompts, panels, and the status line.

`ctrl-g` opens the current composer text in a non-empty `$VISUAL`, falling back to `$EDITOR` only when `VISUAL` is unset or empty, both while idle and while a response is running. Rho temporarily restores the normal terminal before starting the editor and resumes the TUI after the process exits. The editor receives expanded pasted text rather than any collapsed display marker. Rho removes one conventional final line ending from the edited file when it restores the composer. Set `VISUAL` or `EDITOR` to an executable path or a platform-native command line with arguments. Rho does not pick a default editor; if neither variable is set or non-empty, it warns with `EDITOR is not set`.

### Vim mode

Set `/config` → **Display** → **Editing mode** to vim, or set `editing_mode = "vim"` in [`~/.rho/clients/tui.toml`](/configuration/full-example), to edit the main composer with vim-style modes. The menu change applies immediately; a config file edit applies at the next start. The composer rule shows `INSERT` or `NORMAL`. Rho starts each draft in insert mode, where keys type as usual. `Esc` switches to normal mode. In normal mode, press `Esc` twice to stop a running turn.

Normal mode supports:

- Counts before a motion or command, such as `3w` or `2dd`.
- Motions: `h` `j` `k` `l`, `w` `b` `e` and `W` `B` `E`, `0` `^` `$`, `f` `F` `t` `T`, `gg`, and `G`. A single `j` or `k` at the top or bottom row recalls prompt history, like `up` and `down`.
- Operators `d`, `c`, and `y` with a motion, the `iw` and `aw` text objects, or doubled for whole lines (`dd`, `cc`, `yy`).
- `x` `X` `s` `S` `D` `C` `Y`, `r` to replace characters, and `p` `P` to put the last deleted or yanked text.
- `i` `a` `I` `A` `o` `O` to return to insert mode.
- `u` to undo. Each normal-mode command undoes as one step, including text typed after `i`, `a`, `o`, `c`, or a similar command, until `esc`. `ctrl-r` stays prompt history search; use the `redo` binding to redo.

`enter` sends from either mode. Visual mode, `.` repeat, and named registers are not supported. The side chat prompt, pickers, and other fields keep the default editing keys.

## Text streaming

Choose how assistant and reasoning text appears under `/config` → **Display** → **Output streaming**. `Alt+S` cycles it for the running TUI without saving, including during a turn:

- `live`, the default, reveals text as it arrives.
- `paragraph` reveals text through blank-line boundaries. Whitespace-only blank lines and CRLF line endings count; this does not parse Markdown structure.
- `off` holds text until a message boundary, such as reasoning handing off to the answer, a tool handoff, or response completion. It does not wait for the entire agent run.

Switching modes reveals text already received through the normal Markdown renderer, then applies the new mode to subsequent text. Incomplete Markdown stays pending until it can render safely; switching does not end the message or split a code fence. It never hides text already displayed. Model generation, tool execution, tool previews, and cancellation keep running normally; the completed answer is the same. These controls work during a turn without submitting a prompt or restarting the response.

Cancellation and errors reveal held text. A retry discards the failed attempt's pending text.

The config menu and shortcut change the running TUI. Set `output_streaming` in `~/.rho/clients/tui.toml` to choose the startup mode. This does not change provider streaming settings.

## Commands

Type `/` at the start of the message box to open the command palette. Keep typing to filter commands, use `up` and `down` to select, press `tab` to complete the selected command, and press `enter` to run it. With the mouse, click a row to select it, scroll over the palette to move the selection, and double-click a row to complete it like `tab`. A double click never runs a command. Most built-in slash commands run locally. Commands that start agent work say so below.

Suggestions reflect what the session and its model can do. A session that runs on [another runtime](/daemon#external-agent-sessions), such as Claude Code, leaves out the commands that runtime can't run, such as `/hooks` and `/tree`; typing one in full says why. After its first message it offers [the agent's own commands](/daemon#external-agent-sessions) too, and where both have a name, such as `/compact`, `/context` or `/mcp`, the agent's runs if Rho's can't. `/fast` and its argument suggestions appear only for models that support fast mode, and switching models updates the suggestions immediately. You can still type a hidden command explicitly: unsupported actions explain why they cannot run. `/fast off` can disable the saved preference even on a model that does not support fast mode. `/agent:<name> <task>` commands, which orchestration tools such as T3 Code use to start a child agent, are never suggested, but typing one in full in a new session still turns it into that agent.

A single `/` as the first character opens the command palette. Any later `/` characters are treated as normal message text and do not reopen the palette.

A message whose first word starts with `/` but is no command, such as `/etc/hosts has a bad line`, is sent as typed. A word one slip away from a command is not: `/modle` says `did you mean /model?` and stays in the message box, as does an unknown `/<namespace>:<name>`. So does a command such as `/fast maybe`, whose argument is none of those it takes, and its usage shows. A command the session or a running turn cannot run stays there too.

Commands that begin or replace agent work, such as `/compact`, `/handoff`, `/init`, `/prompt:<name>` and `/skill:<name>`, don't wait behind a running turn. Sent during one, with `enter` or `alt-enter`, the command stays in the message box and Rho says to wait for the agent to finish; then `enter` sends it. Commands that only open something here, such as `/side`, `/config` and `/pr`, work during a turn with either key.

| Command | Action |
| --- | --- |
| `/add-dir [path]` | Add a directory to this session's workspace scope. See [additional workspace directories](/tools-workspace#additional-workspace-directories). Without a path, lists the added directories. Unavailable during a running turn. |
| `/advisor [on\|off\|model]` | Toggle or set [advisor mode](/configuration/advisor-mode), which gives the agent an `advisor` tool backed by a second model. `/advisor on` without an advisor model opens a picker first; the mode turns on once a model is selected, and `esc` leaves it off. `/advisor model` changes the advisor model without changing the mode; `esc` keeps the current model. Set its reasoning under `/config` → **Agent** → **Advisor reasoning**. The choice saves to configuration through the [daemon](/daemon#configuration-changes) and applies before the next turn. |
| `/codemode [status\|on\|only]` | Set how the always-available `codemode` tool, which composes other tools (including MCP) in a Starlark script, presents them. `on` keeps direct tools declared so the model can use either; `only` hides them so work goes through `codemode`. `/codemode status` (or bare `/codemode`) shows the mode. Nested calls follow the current `/permissions` mode exactly like direct calls; there is no separate codemode permission level. The `codemode` card shows the script with syntax highlighting. When it finishes, the header shows the nested-call count. The choice saves to `[codemode] mode` and applies to the next model request. See [Codemode](/tools-workspace/codemode). |
| `/login [provider]` | Log in with a provider or an external runtime (Claude Code, Antigravity, Devin, Kiro). No args opens a picker; agent runtimes are marked `(agent runtime)` and nest under a vendor group (Claude Code under **Anthropic**, Antigravity under **Google**), or, with no such group, stand as their own row (Devin, Kiro). Typing a nested method such as `kimi` still finds its group; direct args target a single [provider](/authentication-and-models#providers), `/login claude-code`, `/login antigravity`, `/login devin` or `/login kiro`. |
| `/logout [provider]` | Delete stored provider credentials, or sign out of Claude Code everywhere with `/logout claude-code` (after confirmation). `/logout antigravity` is not available from Rho; see [Antigravity sign-out](/subagents/antigravity#how-to-use-it). No args opens a picker; direct args target a single [provider](/authentication-and-models#providers). |
| `/model [provider/model]` | Open a picker for models with available auth, or choose a provider/model and save it to [configuration](/configuration). Switching a conversation under way to another model hands it off first: the model that wrote it summarizes it, and the new model starts from that summary; a switch back to that model needs no summary (see [context handoffs](/protocol#context-handoffs)). Rho asks before such a switch, from `/model`, the pinned-model cycle keys, a sign-in that moves the session to another provider, or `--model` on a resumed session: `Enter` switches and `Esc` keeps the session as it was. A resume's reasoning level and fast mode wait for that answer; its permission mode applies at once. While the question shows, the cycle key moves it to the next pinned model. A session with nothing said yet, a reasoning or fast mode change, and a Claude Code, Antigravity, Devin or Kiro session switch without asking. A handoff that fails leaves the session on its model, with the error. The picker opens on pinned models when any pin has auth. Press `ctrl-o` to switch between pinned and all models, and `ctrl-p` to pin or unpin the highlighted model. |
| `/remember [global] <text>` | Append one instruction bullet to the project-root `AGENTS.md`, or `~/.rho/AGENTS.md` with `global`. Applies to the current conversation without starting a model turn; the file is re-read when you start or switch to a different session (`/new`, `/resume` of another session, or the next launch). Use a single line; available between turns. See [Project and global instructions](/configuration#project-and-global-instructions). |
| `/remove-dir <path>` | Remove an added directory from this session's workspace scope. Nothing is deleted. Without a path, lists the added directories. Unavailable during a running turn. |
| `/refresh-models` | Have the daemon refresh the cached model list of every signed-in provider, redownload the models.dev catalog, and, when agy is installed, ask Antigravity for its models. |
| `/persistent [on\|off]` | Toggle [persistent reasoning](/providers/openai#persistent-reasoning-gpt-6-3-astra-beta) for GPT-6.3 Astra (beta). Up to 24 hours per turn, potentially much higher cost. Only for the loaded session; Codex endpoint unverified. |
| `/fast [on\|off]` | Toggle or set fast mode for models that support it. The choice saves to configuration, appears as `(fast)` after the model name, and bills at a higher rate. Codex sends a priority service tier. SpaceXSI OAuth `grok-4.7` sends `grok-4.7-build-fast` and stays selected as `grok-4.7`. Subagents do not inherit it; set `fast: true` on an agent instead. |
| `/resume [id]` | List this folder's sessions in the [list of sessions](#all-sessions). With a UUID or prefix, open that session at once, whichever folder it's from. Works while a turn runs: [the turn goes on](/sessions#leave-a-session). If the session reopens on a model that cannot read its history, as after the configured model changed, the first prompt hands the conversation off before it is sent. |
| `/sessions`, `/jobs` | Toggle the [list of all sessions](#all-sessions). |
| `/side [prompt]` | Open a side chat overlay to ask about the session without changing it. Its first message [forks](/daemon#forks) the session as last saved, so the session needs a message of its own first, and a session started with `--no-save` has no side chat. The fork reads the workspace freely, and the overlay denies every approval it asks for, such as an edit or a command, since it can't show one; tools that need no approval, such as MCP tools, still run. It has no subagents, questions, or `ui` surfaces, and the daemon keeps it in memory only. Nothing in it goes back to the session. Messages use the main transcript renderer, including Markdown in streamed replies and the same user-message styling. Click COPY on a code block to copy its source text. Tool activity shows names, not result cards. Empty `/side` opens the overlay, or closes it when already open (a running aside keeps going). `/side <prompt>` opens and sends. Switching to another session keeps it for when you return, until you quit. |
| `/btw [prompt]` | Alias for `/side`. |
| `/tree` | Navigate turns and compaction states in the current session. Continuing from an older state creates a branch. |
| `/triggers` | List the [triggers](/tools-workspace/triggers) of every project. `Enter` opens the session, `r` runs one, `p` pauses or resumes it, `d` deletes it. |
| `/workflow:<name> [inputs JSON]` | Start one workspace workflow in the background without opening the list. See [Start a workflow by name](/workflows#start-a-workflow-by-name). |
| `/workflow` | Open the workflow list. Start a local workflow or saved plan in the background, watch a run as a dependency graph, or press `Delete` to delete a plan/run. Ready runs also offer **Retry start** to launch the existing run after a startup failure; **Watch** only inspects it. The run id is appended to chat context and completion is delivered automatically. Reopen `/workflow` and press Enter on a run to watch; use arrows or `hjkl` to move between graph nodes. |
| `/rewind [turn]` | Preview and restore native file-tool changes from a completed turn of the current branch and every turn after it, then return the conversation to before that turn while preserving the old branch. Enabled by default; opt out with `behavior.workspace_rewind = false` and restart Rho. It does not reverse shell, Git, process, network, database, or service effects (recorded untracked effects show a limited badge). Conflicting or unsupported paths stay unchanged, and a partial restore leaves conversation state unchanged. Checkpoints from the old experimental version cannot be rewound because they lack pre-turn conversation boundaries. See [checkpoint storage and budgets](/sessions#workspace-checkpoints). |
| `/config` | Open the [settings](/configuration#changing-settings) screen: the session's own options, then the agent's and the TUI's setting categories, changed through the daemon. |
| `/child-sessions` | Choose the model and runtime, reasoning level, and permission mode for new child sessions, even during a turn. Choose **Remove override** to follow the starter's settings again. |
| `/permissions [bypass\|auto\|allow_edits\|plan\|supervised]` | Show or change this session's [permission mode](/configuration/permissions). It isn't saved: `/config` sets the mode new sessions start in. Auto prompts for a classifier model if needed. Available between turns. |
| `/info` | Open a single-pane overlay immediately with the running Rho version, provider, model, reasoning level, permission mode, advisor mode, added workspace directories, and [session usage](#session-usage-in-info). Claude Code and Antigravity status and session tree facts fill in after the overlay opens. Press `c` to copy the report, drag to select text, or press `Enter` or `Esc` to close. The report does not stay in the transcript. |
| `/context` | Open a single-pane overlay showing what fills the context window, by source: system prompt sections (Rho instructions, each instruction file, the skills listing, any model prompt), tool schemas (built-in, and each MCP server), messages (including any compaction summary), tool results grouped by tool, and request-only host context. The total matches `/info` and is calibrated to the last provider-reported prompt when available; rows are local estimates (about 4 characters per token) scaled to that total. Press `c` to copy the report, or `Enter` or `Esc` to close. Available between turns. |
| `/changelog [latest]` | Show release notes for this installed version from the bundled changelog. `/changelog latest` fetches notes for the newest published release. |
| `/compact [instructions]` | Immediately summarize older conversation history to reduce future model context. Optional instructions tell the summarizer what must survive, such as the current plan, specific file paths, or an unresolved error (`/compact keep the migration plan and the failing test name`). This works even when auto-compaction is disabled. Auto-compaction runs the same job before a turn when the context is over the threshold. Both show a compact card; the composer stays usable. Press `esc` to cancel. |
| `/handoff [focus]` | Start the conversation over on the current model from a full summary, with none of the recent history kept word for word, for a long session whose context has gone stale. Optional text says what the summary should focus on, as `/compact`'s instructions do. It shows the same handoff card a model switch does. Press `esc` to cancel. |
| `/extensions` | Add, update, remove and review [extensions](/integrations/extensions#review-extensions-in-a-session) and turn them on or off. |
| `/skills` | Show available workspace skills and insert a `/skill:<name>` command for one. Running the inserted command loads the skill through the skill tool before the model responds. Add text after the command to include extra instructions in the same turn. |
| `/theme` | Preview and apply a color theme. Lists the host terminal theme, built-in light/dark schemes, and custom files from `~/.rho/themes/`. Moving the selection previews colors; Enter saves. See [Theme](/interactive-tui/theme). |
| `/hooks` | Reload [lifecycle hooks](/hooks) and open a single-pane overlay showing what each one will run: the resolved argv, working directory, timeout, and environment, and a failed hook's latest failure. Also names any project hooks file ignored because projects' hooks are not trusted; `t` [trusts them](/hooks/protocol#trust) or stops. Press `Enter` or `Esc` to close. |
| `/agents [create]` | With no argument, reload agent definitions and browse them grouped by source (yours, workflow, shared, built in, internal), after any files that could not load and why. Each agent shows a fact sheet (runtime `rho`, `claude-cli`, `antigravity`, `devin`, or `kiro`; model policy; reasoning; tools; source file) and a short prompt excerpt. Enter edits agents under `~/.rho/agents` or the project, configures the model of a reserved internal agent, and opens the full prompt read-only for everything else. Press Delete on one of your agents to delete its definition file after confirmation. `/agents create [request]` starts the guided agent creator when the active agent has `skill`, `questionnaire`, `read_file`, `write`, and `rho`. The creator writes the file with `write`, then checks it with `rho` action `agents`. |
| `/create-agent [request]` | Alias for `/agents create`. |
| `/init` | Survey the repository and create or update its root `AGENTS.md` with project-specific instructions. Preserves existing instructions with targeted edits. Start or switch sessions (`/new`, `/resume`) afterward to reload them. Requires skill, write, and file-edit tools; unavailable in Plan mode or during a model turn. See [Project and global instructions](/configuration#project-and-global-instructions). |
| `/attach` | Open a picker of subagents from this directory and the sessions this one started. A subagent opens read-only in place; a session is followed, as the list of sessions opens one. In a session that another one started, the first row goes back to that session. Works while a turn runs. See [Activity rail](/interactive-tui/activity). |
| `/background` | List what the session runs in the background, and what ended. `Enter` opens one, `s` stops it. See [Background work](/interactive-tui/activity#background-work). |
| `/diff` | Toggle the [**Diff** panel](#side-panels): the uncommitted changes of the git repository you are in, listed under Staged, Unstaged, and Untracked. |
| `/doctor` | Open a single-pane diagnostics dashboard. Rows are grouped into Authentication, Providers, Runtimes, Workspace, Extensions, and Daemon, each with a status marker (`✓` ok, `·` info, `!` warning, `✗` failure) and a hint under any issue. The overlay opens immediately with the instant checks; provider endpoints, the Claude Code binary and login, agy, and the [daemon](/daemon#checking-the-daemon) are probed in the background and fill in as they answer, so it works during a model turn. Authentication lists only signed-in auth modes plus the active one, which warns when its key is missing; unused providers without credentials are omitted. The Antigravity row stays informational when agy is missing or signed out; it runs `agy --version` and `agy models` and warns when agy is older than 1.5.0. No secrets are displayed. Press `Esc` or `Enter` to close. The same checks run headlessly with `rho doctor [--json]`; see [automation CLI](/automation-cli). |
| `/pr [url or number]` | Open the session's [pull requests](#pull-requests): checks, review, unresolved threads, comments and description. With a URL or a number, link that pull request to the session first. |
| `/mcp [reload \| login <server>]` | List configured MCP servers for this session, including in-flight connects. Connecting servers are not treated as failures. `reload` brings the servers in line with config; `login <server>` signs a server that needs it in with OAuth, in your browser. `/doctor` includes the same MCP health row. See [Model Context Protocol](/integrations/mcp). |
| `/limits` | Open a single-pane overlay with the usage windows reported by connected providers. Codex OAuth, Kimi Code OAuth, SpaceXSI OAuth, and OpenCode Go are supported when logged in; absent windows are omitted. The overlay opens immediately, reads cached or last-observed values from the daemon, then fills in live windows as each provider responds. When Claude Code is signed in, Rho reads `/usage` in print mode (`claude-agent-acp --cli -p /usage`; the token stays in Claude) and shows those windows live. Last-observed windows remain as fallback if the read fails. When `agy` 1.5.22 or later is on the daemon’s `PATH`, Rho runs `agy usage --json` and shows each Antigravity model group's 5-hour and weekly quota. Press `esc` or `enter` to close. |
| `/usage` | Alias for `/limits`. |
| `/machines` | List the [machines](/mesh#in-the-terminal) linked with this one, whether each is online and what it may do here, and link another one over ssh or with a link code. It also [keeps settings the same](/mesh#syncing-settings-from-the-terminal) on them, and settles what waits here. Available during a turn too. |
| `/todo` | Open the latest task checklist without a model request, including while the agent is working. The tab updates live, highlights the in-progress item, and opens with it in view. Use `↑↓`, `PgUp`/`PgDn`, `Home`/`End`, or the mouse to scroll; `Esc` returns to the chat. The checklist survives compaction and resume; `/new` clears it. |
| `/spend` | Open a single-pane overlay that summarizes every model request in the [usage ledger](/usage-ledger) on this machine: the equivalent API cost, a spend chart, and cost and token tables for models, providers, and purpose. `Tab`/`Shift+Tab` (or `←`/`→`) switch between Today, 7 days, 30 days, and All time. It opens on Today, which charts spend per hour. Spend is split into **actual** (the cost the provider reported) and **computed** (tokens priced at today's cached models.dev rates when the provider reported none), so subscription usage shows its API equivalent rather than your bill. Models merge across routing prefixes (`x-ai/grok-4.6` and `grok-4.6` are one row). Prices come from the same models.dev lookup as the statusline (including a custom host's `catalog_mode`); a route with no price of its own borrows the same model's price from another provider. Each table shows its top five rows and folds the rest into one `N more` row. Built-in Ollama models show as `local`, rows with no price show `—`, and the summary counts unpriced requests. Reopening shows the last result at once while a fresh read runs. Press `c` to copy the visible range, or `Enter` or `Esc` to close. The ledger is opened read-only. |
| `/export [path]` | Export the current session transcript. Formats: HTML (default), Markdown (`.md`), JSON (`.json`). Omit the path to write a timestamped file under `~/.rho/exports/` (or `$RHO_HOME/exports/`). A directory argument receives that default file name. The path extension selects the format. Existing files are not overwritten; choose a new path. HTML exports render assistant Markdown math (inline `$...$` or `\(...\)`, display `$$...$$` or `\[...\]`) with KaTeX. Live TUI math uses a narrower TXM path; see [Math rendering](/interactive-tui/math). |
| `/copy` | Open an output tree for the current conversation, preview an assistant message, and press Enter to copy it. Works while a response is running and with `--no-save`. Esc closes without copying. |
| `/new` | Start a new session and re-read global and project `AGENTS.md` instructions from disk. Switching to another session with `/resume` or tree selection also reloads instructions; model switches and same-session tree navigation keep the cache. The next message creates a new session folder. While a turn runs, [it goes on](/sessions#leave-a-session) in the session you leave. |
| `/clear` | Alias for `/new`. |
| `/title <name>` | Rename the current session. Replaces any auto-generated title. |
| `/help` | Show keyboard shortcuts and composer controls in a searchable overlay. |
| `/exit` | Quit the TUI. |

Custom prompt templates loaded from prompt files or [`[prompt_templates]`](/configuration#prompt-templates) also appear in the command palette. Completing one inserts its prompt into the composer so you can add or edit text before sending. A template with argument placeholders lists them in its usage hint and completes to its command instead, so you can type the arguments first. A template submitted during a running turn stays in the message box, as [any such command](#commands) does; press `enter` once the turn ends. The palette lists a template file added while Rho runs as soon as you type `/`, and submitting a template the palette did not list yet waits for the session to read its files again.

### Session usage in `/info` {#session-usage-in-info}

`/info` shows the session's input, output, cache read and cache write tokens, its cache hit rate, and its cost. The daemon reads them from the [usage ledger](/usage-ledger), so they are still right after you reopen the session or restart the daemon.

- **What they include:** the tokens and the daemon's cost cover the same requests: the session's turns, compactions, titles, suggested messages, advisor and permission classifier, the pings that [keep its prompt cache warm](#status-line), and every request of the sessions it started directly, such as its subagents.
- **Input tokens** leave out cached ones. Input, cache read, and cache write together are everything the prompts held.
- **Cache hit** is the share of prompt tokens read from the provider's cache, over the requests whose provider reports cache reads. Without such a request there is no rate.
- **Missing rows:** a count no provider reported has no row. A daemon before 3.35 reports none of them.

### Pickers

Some commands replace the message box with a picker. Use `up` and `down` to select, type to filter by case-insensitive regex, press `tab` to autocomplete the filter from the highlighted item, press `enter` to confirm, and press `esc` to cancel. In conversation and internal-agent model pickers, press `ctrl-p` to pin or unpin the highlighted model; pinned models are saved in config and shown first in both picker types. Press `ctrl-o` to switch the list between all authenticated models and pinned models only. `/config` starts with a short category browser. Its search matches the settings listed inside each category. Press `enter` to open a category or a setting and `esc` to return; `enter` on an on/off setting toggles it in place. Changes save at once and return to the same category so you can keep adjusting its settings.

Short confirmations and some credential prompts use an inline list instead of a filterable picker. The arrow marks the focused option, with its label in bold and its shortcut beside it. Explanations wrap beneath each label, and the list scrolls to keep the focused option visible in short terminals. Use `Up`/`Down` or `Left`/`Right` to move, `Enter` or `Space` to choose, or press an option's shortcut to choose it immediately. Unavailable options are dimmed and skipped. `Esc` cancels or returns to the parent picker.

`/limits` uses the same overlay chrome as those pickers, but as a single scrolling pane of usage bars rather than a two-column list. It is not a picker: `up` and `down` scroll, and `enter` or `esc` close it.

`/limits` requires a daemon with `rho/limits/read` on its own socket. It uses the same credential overrides as the model picker. The daemon keeps provider reads in memory, so restarting it clears those cached values. Claude Code observations still live in the Rho home. CLI probes use the daemon machine's default profile, not a project's environment or the terminal's executable search path. A conflicting profile, such as a custom `CLAUDE_CONFIG_DIR`, can leave that section unavailable. An older daemon needs an update and restart; the TUI won't probe providers itself.

`/side` (and `/btw`) uses that same overlay chrome with its own transcript and prompt. `Enter` sends to the aside. `Esc` closes the overlay without cancelling its reply, so you can keep using the main chat while the aside runs in the background. Use `/side` or `/btw` again to return to its transcript and any unsent draft. The aside's prompt edits like the main composer: `Shift+Enter` (or the newline binding) adds lines, word and arrow keys move the caret, Up and Down recall the aside's own earlier prompts, large pastes collapse into a marker, the external editor binding opens the draft, and clicking or dragging places the caret and selects text. The prompt stays pinned below the aside's transcript while the transcript scrolls. `Ctrl+C` clears the aside's prompt first; with an empty prompt, it cancels only the running aside and does nothing when the aside is idle. Up and Down scroll the aside's transcript when the prompt is empty and there is no earlier prompt to recall.

## Side panels {#side-panels}

The left panel holds [**Sessions**](#all-sessions), the right one **Diff**, [**PR**](#pull-requests), [**Background**](/interactive-tui/activity#background-work), and **Todo** as tabs. Both work while a turn runs and while you have a draft in the message box. On wide terminals a panel docks beside the chat; on narrower ones only the focused pane shows.

- `Ctrl+T` toggles the left panel and `Alt+J` the right one. A closed panel opens on the tab you used last. An open one gets the keyboard, or closes if it already has it. `/sessions`, `/diff`, `/pr`, `/background`, and `/todo` go straight to their tab.
- `?` in a panel shows that panel's keys in its place; `Esc` or `?` goes back. Only in a text field, such as a new session's prompt, does `?` type itself. To filter Sessions by a question mark, paste it.
- `←` and `→` switch tabs on the right, as does a click on a tab.
- **Diff** shows the patch of the selected file under the list. `Enter` gives the patch the whole panel and `Esc` goes back to the files; with the mouse, click a selected file and then its name above the patch. It reads the files again after each tool and shell command, and when the terminal gets the focus.
- `Esc` returns to the chat. It keeps the panel open where both fit and closes it where they don't. `q` or a click on `×` closes the panel.

## Login and models

`/login`, `/logout`, and `/model` behavior, including Claude Code and Antigravity handoff, is on [Authentication and models](/authentication-and-models). Logging in does not normally switch the active model. If Rho started signed out, it can switch automatically only to a model listed by that login. A built-in list opens the model picker instead.

Press `ctrl-p` on a highlighted picker row to pin or unpin that model. Pins are stored in `model.favorite_models` and appear first, in pin order, in conversation and internal-agent pickers. From the composer, `ctrl-p` cycles that list forward, and `ctrl-shift-p` cycles backward on terminals that report it. Both are configurable as `cycle_pinned_model` and `cycle_pinned_model_back` under [`[keybindings]`](/configuration/full-example) in `~/.rho/tui.toml`. The picker's pin toggle follows `cycle_pinned_model`. Its all/pinned toggle follows `toggle_tool_output`.

The picker opens on the pinned list when any pin has auth. `ctrl-o` switches between pinned and all authenticated models. That view lasts for the session. Unpinning the last visible pin while the pinned list is open returns the picker to all models. Direct `/model provider/model` and `/model @alias` still resolve against the full catalog.

Cycling pins maps an unsupported reasoning level to a supported one. An ordinary `/model` or picker switch still rejects an incompatible explicit level. A cycle requested during a provider turn applies when the queued switch lands.

`/model` stays available during a run. The current run keeps its model through the remaining steps and tool calls. Rho applies the queued change after the agent loop ends, before the next queued message. Selecting another model before then replaces the pending choice. Rho asks before a switch that hands off, as it does between turns. Once agreed, the queued switch hands the conversation off when it lands, so the next message starts from the summary; the status line says `handoff to <model> after this turn`.

A handoff shows as a `handoff <from> → <to>` card: while the summary is written, then with the context before and after it and its cost, or with why it failed and the model the session is still on. Press `Ctrl+O` on the card to read the summary the new model starts from.

A turn never starts on history its model cannot read: before its first request, Rho hands off whatever another model wrote that this one cannot be sent. If that handoff fails, the turn fails and its prompt is not sent.

Internal agent overrides: [Internal agent models](/configuration#internal-agent-models).

## Mouse

Everything clickable reacts when you hover over it. In pickers, prompts, and palettes, a single click selects or focuses and a double click does what `enter` would. Buttons such as copy targets, status line fields, and an attachment's `✕` act on a single click.

- **Pickers:** click a row to select it and double-click to choose it. The wheel scrolls the list.
- **Questionnaires, approvals, and confirmation prompts:** click a choice to focus it and double-click to confirm it. Clicks are ignored until the prompt has been drawn, so a stray click cannot move an approval off **Deny** before you see it.
- **`/`, `$`, and `@` palettes:** click a row to select it, and scroll over the palette to move the selection. Double-click completes the row like `tab`; it never runs a command.
- **Side panels, popups and side chat** (`/diff`, `/pr`, `/todo`, `/limits`, `/doctor`, `/hooks`, `/info`, `/spend`, `/side`, and similar): drag across text to copy it, drag the scrollbar to scroll, and click a copy target to copy it.
- **Status line:** click the model or provider to open `/model`; reasoning to cycle its level; context, cost, or the cache-warming counter to open `/info`; permission mode to open its picker; and a sign-in warning to open `/login`.
- **Attachments:** click the `✕` after a queued attachment's label to remove it. Clicking the preview or label does nothing, and a double click removes only one attachment.

## Status line

Approval prompts are documented with [permission modes](/configuration/permissions). `plan`, `auto`, and `supervised` appear dim. `bypass` appears in warning style.

Next to the path and branch, the status line shows the number of the branch's pull request, or of the newest one linked to the session when the branch has none. In a folder that is no repository itself, it names the repository too, as in `parcel #12`: for the newest linked pull request, else for one of the [repositories inside it](#pull-requests), an open one first. The [daemon](/daemon#pull-requests) reads it, from GitHub or any forge in [`[forges]`](/configuration#source-control-forges).

| Color | Pull request |
| --- | --- |
| Green | Ready to merge: its checks passed, nothing conflicts, and no review is missing |
| Red | A check failed, it conflicts, or a reviewer asked for changes |
| Dim | Anything else, such as a draft, running checks or a review it still needs |
| Accent, with `merged` | Merged |
| Plain, with `closed` | Closed without merging |

While the terminal has the focus, the daemon reads the pull request every 30 seconds. Without it, it reads every 5 minutes and doesn't look for conflicts and reviews: the last ones it read stand until a new commit is pushed. After a `gh pr` or `git push` command it reads the pull request at once either way. A terminal that doesn't report focus, such as tmux by default, counts as focused for 10 minutes after launch and after each key or click. Before the first message of a folder's first session, no number shows. A pull request opened from a fork shows only once it is linked to the session.

While Rho keeps an idle session's prompt cache warm for a long process, the status line shows `warming cache · n/max`: the pings sent so far, of the most it sends before it lets the cache expire. A terminal too narrow for every field drops this one first.

While [advisor mode](/configuration/advisor-mode) is on, the top composer divider names the reviewing model, for example `advisor: anthropic/claude-fable-5`. It reads `advisor: no model` when the mode is on but no model is set. Nothing reviews the session in that state. Advice arrives as an `advisor` tool card.

## Pull requests

`/pr` opens the **PR** tab of the right [side panel](#side-panels), which stays open beside the chat. It shows the pull request of the branch and those linked to the session, one at a time, or a list of them when there are more than three, or when the folder holds more repositories than the daemon follows. It opens on the one the status line shows. Checks that failed come first. In a folder that is no repository itself, it also shows the pull requests of the branches that the repositories inside it have checked out. After a `git push`, a new one shows at once in the repository used last, and within 5 minutes in another. When the [daemon](/daemon#pull-requests) can't read a pull request, `/pr` says why: you are signed out, for example, or its GitHub API budget is nearly used up.

| Key | Action |
| --- | --- |
| `Tab`, `Shift+Tab` | Next or previous pull request |
| `m` | Merge |
| `c` | Write a comment; `Enter` sends it, `Shift+Enter` starts a new line, and `Esc` keeps it for later, until you leave Rho |
| `r` | Mark a draft ready, or turn a ready one into a draft |
| `o` | Open in the browser |
| `u` | Unlink from the session |
| `↑↓`, `PgUp`, `PgDn`, `Home`, `End` | Scroll |

A comment or a question closes when you go back to the chat, and `c` brings the comment back.

`/pr` offers what the forge lets Rho do, so on a forge whose [adapter](/integrations/forge-adapters) lists no actions, only the keys that need none show.

A merge asks first. The question names the method, the commit, the checks that aren't green, and a review or a conflict that stands against it, and `Tab` changes the method where the repository allows several. `Enter` works once the question has been on screen for a moment, so one typed too early merges nothing. Only the commit in the question is merged: after a new push, Rho refuses and shows the new commit. For a pull request that changes [several repositories](/integrations/forge-adapters#pull-requests-across-repositories), the question names the commit in each, and a push to any of them counts.

A session that started others always opens on the list, with the pull requests of all of them, at any depth. Failing ones come first, then those with conflicts, those ready to merge, and those that passed, are open or still running. A pull request is `ready` when its checks passed, nothing conflicts and no review is missing; `passed` speaks of its checks alone. Other drafts are folded into one row, and merged and closed ones by the session that led to them. A pull request several sessions link shows once. The work of another lead the session started isn't listed; the last line names it, along with sessions the daemon can't find and how many more repositories the folder holds than the 100 it follows.

| Key | Action |
| --- | --- |
| Type | Filter by numbers, titles, repositories, states and sessions, folded rows included |
| `Enter` | Open the pull request, with the keys above except `Tab`, or unfold the row |
| `Esc` | Clear the filter; from a pull request, go back to the list |

A pull request opened from the list says which sessions link it. `u` names the session it unlinks from, and `Tab` picks another where several link it.

`/pr 15` links pull request 15 of the workspace's repository, and `/pr <url>` one of any repository the daemon can read. Linking needs a session, so send a message first in a new one.

## Removed commands

Rho 3 removed `/goal` and `/computer`. For `/goal`, state the outcome you want in your prompt. [Upgrading to Rho 3](/upgrading-to-3#removed) lists everything else that changed.

## Requests while you write

A question, an approval, or a request for a secret can open while you write a message. The message stays as it is, attachments and undo included, and keeps the keyboard; the request shows above it. Press `Tab` to go to the request, and `Tab` again to come back to the message. In a form with several questions, `Tab` comes back from the last question and `Shift+Tab` from the first. In a `!` shell command `Tab` completes paths, so press `Esc` to leave shell mode first.

`Esc` on a question or an approval also goes to the message box. It answers nothing: the request stays open above it, with what you chose, and `Tab` goes back. In the message box, press `Esc` twice more to stop the turn and close its requests. In a request for a secret, `Esc` declines.

With an empty message box, a request takes the keyboard when it opens. It ignores keys for the first moment, and for as long as you go on typing, so an `Enter` meant for something else never answers it. Its key hints show once it takes keys. Text typed in that moment, or text the request has no field for, goes to the message box.

## Questionnaires

A form with several questions shows one question at a time. Up and Down move among that question's choices. Tab moves to the next question, and Shift+Tab moves to the previous question. Enter confirms the current question and moves forward, or submits on the last question. Esc goes to the message box and [leaves the form open](#requests-while-you-write). Ctrl+C clears the current answer, and a second Ctrl+C dismisses the form: the agent is told and goes on without an answer. The footer under the choices lists the keys that apply.

You can also use the mouse. Click a question's tab to show it, and click a choice to select it; on a multi-select question, each click toggles the choice. Double-clicking a single-select choice confirms it like Enter.

Afterwards the transcript shows each answer with its question.

Confirmation prompts, such as deleting a session, work the same way: click an option to focus it, and double-click it to confirm.

## Questionnaire fallbacks

The model decides for each questionnaire whether it could carry on without
you. If it could, it gives every required question an `if_unanswered` answer and states
its assumption; the form then shows a countdown such as `Continuing with nextest
in 4:32`, with the assumption under it, and expires after the
[questionnaire timeout](/configuration#questionnaire-timeout) (5 minutes by
default). A form it truly needs you for has no fallback and waits until you
submit or dismiss it. A preselected default is never a fallback.

Any keyboard, paste, or mouse interaction, `Esc` included, pauses the countdown permanently for
that form. Typing a message under the form does not; going to it with `Tab` does. Nothing automatically submits while you edit. Mouse movement counts
as interaction, even without a click. Explicit submit still returns your answers
with `source: "user"`. Expiry returns the fallback with
`source: "timeout_fallback"` and a note telling the model you did not answer,
plus a transcript notice, not a user message. A daemon session's question that the session which started it
answers through the `sessions` tool returns its answers with `source: "session"`. Neither fallback answers nor silence grant authorization. Fallbacks are for safe, reversible decisions, never permissions, purchases, destructive actions, or other authorization.

The daemon answers an expired form, not the TUI, so a form expires on time even
with no client attached. Requests show one at a time, oldest first, and a form's
countdown starts only once the requests before it close: a form queued behind
another question or an approval then gets its whole timeout.

## All sessions {#all-sessions}

**Sessions** opens in the left [side panel](#side-panels). `/sessions` and `/jobs` toggle it with every session on this machine, in any folder, and `/resume` toggles it with only the sessions of this folder and of the worktrees Rho made from it. It works during a turn too. At 100 columns or wider, the list and chat show side by side; in a narrower window, only the focused pane shows. Rows group into **Bots** (including their channels), **Needs you**, **Working** (with queued sessions after active ones), and **Recent** (newest first).

| State | Meaning |
| --- | --- |
| `!` | An approval, a question or something on its [surfaces](/tools-workspace#surfaces) waits for a person |
| `✗`, `✓` | Its last turn failed or finished, and nobody has seen it since |
| `●`, `○` | A turn runs, or waits for a slot |
| `◌` | Between turns, while its agent watches an open pull request |
| none | At rest |

After the title come the project, the pull request, and how long the turn has run or how long ago the session changed. What a session started is folded under it (`▸ 3`), except when it needs you. The current session is bold, and the selection highlight shows only while the list is focused. Under a row, the list shows what it asks, why it failed, or how many items wait on its surfaces (`2 waiting`).

| Key | Action |
| --- | --- |
| Letters | Filter by title, project, folder, state, branch, agent, model, pull request number, session id, or first and last message |
| `Up` / `Down`, `PgUp` / `PgDn`, `Home` / `End` | Select |
| `Right` / `Left` | Unfold or fold what a session started |
| `Enter` | Open the session and focus the chat (keeping the list docked in a wide window). The TUI moves to its folder. A subagent's run opens read-only in place |
| `Del` | Delete the session, after `Enter` |
| `Tab` | Make letters act on the selected session, as below; the footer shows them. `Tab` again selects the next one that needs you, if there is one |
| `Esc` | Back out, clear the filter, then return to the chat (keeping the list docked in a wide window; closing it in a narrow one) |
| `Ctrl+C` | Back out of a field or confirmation, then return to the chat without clearing the filter (keeping the list docked in a wide window; closing it in a narrow one) |

After `Tab`, `y`, `a`, and `d` allow an approval once, allow it for the session, or deny it. `m` sends a message, `s` stops the turn after `Enter`, `r` renames, `n` starts a session, in its own [worktree](/daemon#sessions-in-worktrees) if you press `Tab` while typing, and `c` copies the session's id. To answer a question or a plan, open its session.

Click a row once to open it, or click the chat while the list is open to type there. Drag the divider to resize the list, and use the scroll wheel over whichever pane the pointer is on.

The list leaves out sessions whose folder is gone, unless it was a worktree the daemon removed, which opening the session [adds back](/daemon#sessions-in-worktrees). `rho sessions cleanup` offers to delete every session whose folder is gone, those included, and `rho sessions rm <ID>...` deletes several at once, such as all of a folder's. See [sessions](/sessions#listing-renaming-exporting-and-deleting-sessions).

What you were typing [stays with the session you leave](/sessions#leave-a-session). Under `--no-save`, no session can be opened from the list.

## Activity rail

Live turns, background agents, workflows, and processes hang off a spinner at the bottom of the transcript. Click a row to open it, or run `/background` to list, read, and stop them. Details: [Activity rail](/interactive-tui/activity).

## Attachments

Paste images with `ctrl+v` when a host clipboard helper is available, or drop a filesystem path. Rho accepts PNG, JPEG, GIF, and WebP images and extracts text from common document types into a bounded attachment.

Details: [Attachments](/interactive-tui/attachments).

## Transcript display

The TUI owns the transcript viewport (use its scroll controls, not terminal scrollback). Headings, copy actions, jump-to-bottom, and stale-stream handling are documented separately.

- [Transcript display](/interactive-tui/transcript)
- [Theme](/interactive-tui/theme)
- [Mermaid diagrams](/interactive-tui/mermaid)
- [Math rendering](/interactive-tui/math)

## Related

- [Automation and CLI](/automation-cli) for one answer and then exit
- [Sessions](/sessions) for resume and history
- [Activity rail](/interactive-tui/activity) for background work
