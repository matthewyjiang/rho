# Activity rail

Parent: [Interactive TUI](/interactive-tui).

While a model turn, background `agent` run, or `process` job is live, Rho keeps a spinner at the bottom of the transcript and hangs rail rows off it as one tree. The rail stays visible in zen mode.

The spinner aggregates parent work and background counts, for example `running tool · 2 agents · 1 job · 1m 12s`. When the parent turn is idle but background work remains, it stays up as `1 job running`, `2 agents working`, or `2 agents · 1 job`. On narrow widths the label drops elapsed time first, then compresses.

The rail shows at most two agent rows and two process rows. In a [daemon](/daemon) session, the agents are its subagents and the sessions it started with the `sessions` tool; both count in `N agents`.

| Row | Shows | Action |
| --- | --- | --- |
| Subagent | Role, generated title, current tool or action, elapsed | Click to attach. Hover shows `⏎ attach` and keeps the timer |
| Started session | Agent (unless it's the default agent), title, what it's doing (`needs input` when it waits on a person, `✓ idle` once its turn ended), and how long its turn ran | Click to follow the session between turns, as `/jobs` attaches one. A draft in the composer refuses it, since following clears the composer. The row stays while the session's turn runs, and for 10 seconds after |
| Process | Command, freshness, and elapsed. No process id | Click to peek captured output. Read-only, no stop. Hover shows `⏎ peek` |
| Overflow | `2 more agents · /attach` or `1 more job` | Replaces the last row when more runs are live than fit |

A process peek replaces the session with that job's captured stdout and stderr. The parent session keeps running. Up, Down, Page Up, Page Down, Home, and End scroll. `q` or Escape returns. There is no stop or kill from this view.

Process freshness is `running` while output is recent, then `quiet 4m 12s` after 60 seconds of silence. Past five minutes of silence the elapsed column tints as a warning.

Finished rows show a verdict until their result reaches the transcript. The row leaves in the same repaint as the result card, so a verdict, including a failure, never vanishes before you can read it.

| Kind | Verdicts |
| --- | --- |
| Agent | `✓ done`, `✗ error`, `✗ stopped` |
| Process | `✓ exit 0`, `✗ exit 101`, `✗ timed out`, `✗ terminated`, `✗ failed to start` |

## Watch a subagent

`/attach` or a rail click opens a read-only view of a delegated run in place. The parent session keeps running. The view shows the delegated prompt, reasoning, assistant output, tool activity, usage, and final state. It has no message box and cannot submit prompts or change the subagent environment.

`/attach` opens a picker of subagents from the current directory, then the sessions this session started, each under the agent it runs as. It starts on running ones: a session shows while its turn runs or it waits on you. Ctrl-R includes finished transcripts and sessions between turns. Each badge is coloured by outcome (running, done, error, stopped). The side pane shows a run card: model and reasoning, elapsed time, tokens and cost when reported, the delegated task, and the newest output, final result, or error. A session's card shows its id and how long its turn ran. `Enter` on a session follows it between turns, as a click on its rail row does, so the overflow row's `/attach` reaches every session the rail has no room for.

In the in-place view, Up, Down, Page Up, Page Down, Home, and End scroll. Tab, Shift-Tab, Left, and Right cycle other running subagents. Click a truncated tool card, or press Ctrl+O, to expand or collapse it. `q` or Escape returns to the composer. Ctrl-C quits Rho. If the parent hits an approval, questionnaire, or turn completion while you are attached, the footer notes it. The view does not yank you back.

For external runtime runs, attach also shows `runtime_session_id` when present; for `claude-cli` runs you can open the Claude transcript with `claude-agent-acp --cli --resume <session-id>`. Storage and lifecycle: [Attachment and artifacts](/subagents/attachment-and-artifacts).
