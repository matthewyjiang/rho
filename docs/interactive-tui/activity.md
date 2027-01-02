---
title: Activity rail
---

Parent: [Interactive TUI](/interactive-tui).

While a model turn, background `agent` run, or background `process` is live, Rho keeps a spinner at the bottom of the transcript and hangs rail rows off it as one tree. The rail stays visible in zen mode.

A turn that waits for a slot of the [agent budget](/daemon#subagents) shows `queued`, without a time.

While a turn waits to ask a failing provider again, it counts down, as in `rate limited · retrying in 12s`.

While tools run, the line says what they do, such as `reading 3 files`, `editing files`, or `running a command`; calls of several kinds are only counted, as in `running 2 tools`.

The spinner aggregates parent work and background counts, for example `running a command · 2 agents · 1 process · 1m 12s · Alt+J`. The key is the one that opens [Background](#background-work); while that key would open another tab, the line names `/background` instead. When the parent turn is idle but background work remains, it stays up as `1 process running`, `2 agents working`, or `2 agents · 1 process`, with no time of its own: each row shows how long its work ran. Once nothing runs, the spinner stops, even while a finished row stays. Agents that wait are counted apart from those that work, such as `1 needs input · 2 agents working · 1 queued`. On narrow widths the label drops the key hint first, then elapsed time, then compresses; how many need input goes last.

The rail shows at most two agent rows and two process rows. An agent that needs an answer gets a row before one that doesn't. In a [daemon](/daemon) session, the agents are its subagents and the sessions it started with the `sessions` tool; both count in `N agents`.

| Row | Shows | Action |
| --- | --- | --- |
| Subagent | Role, generated title, current tool or action (`needs input` while its question waits for your answer), elapsed | Click to attach. Hover shows `attach` and keeps the timer |
| Started session | Agent (unless it's the default agent), title, what it's doing (`needs input` when it waits on a person), and how long its turn ran | Click to follow the session, as the [list of sessions](/interactive-tui#all-sessions) opens one, also while a turn runs. [Your unsent text stays](/sessions#leave-a-session) with the session you leave, and the first row of `/attach` goes back to it. The row shows while the session's turn runs or it waits on you; once its turn ends, it folds into the finished row for 10 seconds |
| Finished agents | `✓ 3 finished`; with `✗ 1 failed` or `1 stopped` when any failed or was stopped | Every subagent and started session that ended folds into this one row, after the live ones, so a finished child never takes a working one's place. Click to open `/attach` with finished runs and sessions between turns shown |
| Process | Command, freshness, and elapsed. No process id | Click to read its output. Hover shows `peek` |
| Overflow | `2 more agents · /attach` or `1 more process` | Replaces the last row when more runs are live than fit. It counts the working agents it hides, which its `/attach` lists; a finished row it hides is listed there with Ctrl-R |

Process freshness is `running` while output is recent, then `quiet 4m 12s` after 60 seconds of silence. Past five minutes of silence the elapsed column tints as a warning.

Finished rows show until their result reaches the transcript. The row leaves in the same repaint as the result card, so a verdict, including a failure, never vanishes before you can read it. A finished agent counts in the finished row, which says how many failed (`✗ N failed`) or were stopped (`N stopped`); while working agents fill the rail, it gives way to them. `/attach` shows each one's verdict (`✓ done`, `✗ error`, `✗ stopped`). A process row shows its own verdict: `✓ exit 0`, `✗ exit 101`, `✗ timed out`, `✗ stopped`, or `✗ failed to start`.

## Background work

`/background` lists the processes, subagents, and workflow runs of the open session: what runs first, then what ended, newest first, with how it ended (`done`, `exit 3`, `exited` without a code, as after a crash, `failed`, `stopped`, or `ended` when Rho didn't see how). It works during a turn, and also when nothing runs any more. It is a tab of the right [side panel](/interactive-tui#side-panels), which `Alt+J` opens on the tab you used last. Change that key with [`toggle_right_panel`](/configuration/full-example). If your `[keybindings]` already use `Alt+J` for something else, that keeps the key.

- `Enter` opens the selected one: a process's output, a subagent's [read-only view](#watch-a-subagent), or a workflow run. A workflow run opens only between turns.
- `s` asks whether to stop the selected one; `Enter` stops it.
- `Esc` returns to the chat. `q` closes the panel. `?` shows all its keys.

A process's output replaces the session until you press `Esc`, and follows new lines while you are at the end. The parent session keeps running. Up, Down, Page Up, Page Down, Home, and End scroll, and `c` copies all of it. Rho can drop a process's output 30 minutes after it ended, sooner once the session has run more than 64 processes, and when the daemon stops; the view then says `output no longer kept`.

Background work goes on after you quit, so Rho prints what is left, such as `1 process still running`. Reopen the session to stop it.

## Watch a subagent

`/attach` or a rail click opens a read-only view of a delegated run in place. The parent session keeps running. The view shows the delegated prompt, reasoning, assistant output, tool activity, usage, and final state. A question the subagent asks shows as `waiting for an answer in the parent`, where you answer it, then with its answers. It has no message box and cannot submit prompts or change the subagent environment.

`/attach` opens a picker of subagents from the current directory, then the sessions this session started, each under the agent it runs as. If another session started this one, that session comes first. It starts on running ones: a session shows while its turn runs or it waits on you. Ctrl-R includes finished transcripts and sessions between turns. Each badge is coloured by outcome (running, done, error, stopped). The side pane shows a run card: model and reasoning, elapsed time, tokens and cost when reported, the delegated task, and the newest output, final result, or error. A session's card shows its id and how long its turn ran. `Enter` on a session follows it, as a click on its rail row does, so the overflow row's `/attach` reaches every session the rail has no room for.

In the in-place view, Up, Down, Page Up, Page Down, Home, and End scroll. Tab, Shift-Tab, Left, and Right cycle other running subagents. Click a truncated tool card, or press Ctrl+O, to expand or collapse it. `q` or Escape returns to the composer. Ctrl-C quits Rho. If the parent hits an approval, questionnaire, or turn completion while you are attached, the footer notes it. The view does not yank you back.

For external runtime runs, attach also shows `runtime_session_id` when present; for `claude-cli` runs you can open the Claude transcript with `claude-agent-acp --cli --resume <session-id>`. Storage and lifecycle: [Attachment and artifacts](/subagents/attachment-and-artifacts).

## Other sessions

The left end of the message box's top rule counts the daemon's other sessions that want you, the strongest reason only: `3 need you`, else `1 failed`, else `2 done`. `Ctrl+T` [lists them](/interactive-tui#all-sessions).

- A session needs you while an approval or a question of its waits for a person, or something on its [surfaces](/tools-workspace#surfaces) does, during a turn and after it. It counts once, however much waits, and you can still message it. A failed turn goes first until you open the session.
- It has failed or is done from the end of its turn until you open it, here, in another Rho terminal or in Rho UI. Following the turn to its end in `rho attach` on a terminal or in an ACP editor counts too, but an ACP v1 editor hears only the ends of turns it prompted. A turn you stop is neither.
- A session another session started counts only while it needs you: its starter reads how its turns end.
- While the open session asks you something, the rule carries that request's keys instead.

An unfocused terminal is [notified](/configuration) of the same, and the window's title carries the number that need you. Nothing is counted in a `--no-save` session, or with a daemon that is stopped or from before 3.14.
