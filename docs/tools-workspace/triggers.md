---
title: Triggers
---

Parent: [Tools and workspace](/tools-workspace).

A trigger sends a prompt to a session when something happens: every so often, at a time of day, or when you or a script run it. With a check, a shell command, it sends only what that command hasn't printed before, and nothing when there is nothing new.

Triggers need Rho running, so timed ones suit a machine that stays on. Whatever came due while Rho was off runs once when Rho is back, however often it was missed, and shows when it was due: `15:20 · due 09:00`.

## Add one

Ask Rho: "every morning at 9, tell me what changed since yesterday", or "look at it when CI fails on main". It adds a trigger that runs in the same session.

Or use the command line, where each run gets a new session in the current folder, unless `--session` names one:

### Run once

```bash
rho triggers add report 'Summarize last night' --once 2026-12-27T09:00:00-08:00
rho triggers add builds 'Read both results' --once --every 5m --check ./both-done
```

Put the prompt before `--once`: a value immediately after it must be a timestamp. Use a future timestamp with a UTC offset, or check until the first successful result with output. The check runs at setup unless you give a timestamp as well, in which case checks start then. Empty or failed checks don't deliver the prompt. With the `trigger` tool use `once` with the timestamp, or `once: true` with `every` and `check`.

A one-time trigger takes one of the same 25 slots until a turn reads its prompt, then it is deleted. Running it by hand counts too. A failed or cancelled turn doesn't start another. If Rho crashes just as a turn reads the prompt, it can be delivered twice, as with any trigger. Older versions of Rho can't use triggers while any one-time trigger remains.

### CI on main

```bash
rho triggers add ci-main "CI failed on main. Find out why and tell me how to fix it." \
  --every 10m \
  --check 'gh run list --branch main --status failure --limit 20 --json url --jq ".[].url"'
```

Each failed run has its own URL, so each is sent once. The failures there are now count as seen.

### A morning summary

```bash
rho triggers add morning "Summarize what changed in this repository since yesterday morning, in five lines." \
  --at 09:00
```

Without a check, it runs every time.

### New issues

```bash
rho triggers add issues "Read each new issue and say what you'd do about it. Change nothing." \
  --every 1h \
  --check 'gh issue list --limit 50 --json url,title --jq ".[] | .url + \" \" + .title"'
```

## Open one session for each item

Use `--per-item` when your check reports on several things, such as pull requests, builds or issues, and later news on one should go to the session that already knows it. The first word of each line says which item it is, so `4211 build failed` and later `4211 passed` go to the same session:

```bash
rho triggers add prs "This pull request changed. Say what is new and what it needs." \
  --every 10m --per-item \
  --check 'gh pr list --state all --limit 100 --json number,state,headRefOid,title \
    --jq ".[] | \"\(.number) \(.state) at \(.headRefOid[:7]): \(.title)\""'
```

This check prints lines such as:

```text
4211 OPEN at 3f2a91c: Fix the login page
4207 MERGED at 90be1d4: Add dark mode
```

As with any check, what it prints when you add the trigger only counts as seen. When someone then pushes to 4211, its new line opens a session named `prs · 4211`. Its later news goes there too, such as when it is merged. Sessions of different items work side by side.

- **Start each line with an id you control.** If your lines start with `The` or `Build`, that is the item, and all of them go to one session. Rho shows the items when you add the trigger and in the list, such as `2 items: 4211, 4207`. If they are wrong, fix the check, then remove the trigger and add it again. Take line breaks out of text others wrote, or its second line counts as an item of its own.
- **All items share the [daily limit](#let-one-run-more-often).** Each time a session gets news, that is one run. Lines beyond the limit wait, and the list says how many, such as `12 lines waiting`. They are sent once there are runs again, if the check still prints them, so let it print more than a busy day brings.
- **Rho keeps up to 200 items.** After that, the one that was quiet for longest makes room. Its session stays, but its next line opens a new one.
- **Changing the folder, agent or permission mode starts over** with new sessions for all items.

To send the lines yourself, leave out the check and the schedule, and pipe them to `rho triggers run prs --stdin`. Then all of them are sent or none.

`--per-item` doesn't go with `--session` or [`--once`](#run-once).

## Write a check

- **Print one line for each thing worth telling, with an id in it**, such as a URL. A line is new if the check hasn't printed it lately: Rho remembers the last 2,000 different lines. A line with the current time in it is always new.
- **Exit with 0**, also when there is nothing to say. Any other exit counts as a failed check: nothing is sent, and the list shows `Check failed` with what it said. `grep` exits with 1 when it finds nothing, so end such a check with `|| true`.
- **Start a check that has a pipe with `set -o pipefail;`.** Without it only the last command's exit counts: when the first one fails, the check looks as if there were nothing to say.
- **Ask for enough lines.** `gh` lists 20 to 30 unless you pass `--limit`, so with more than that between two runs, some are never seen.
- **Keep a check's script outside the folders agents edit**, such as in `~/.local/bin`. Rho asks about the command when the trigger is added, not when the script it calls changes.
- A check that prints nothing clears what Rho remembers, so a problem that went away and comes back is told again.
- It runs in the session's folder, with your login shell's environment, for up to 60 seconds.

When you add a repeating trigger, its check runs once. A check that fails is refused, and what it prints counts as seen: the trigger starts with what is new from then on. For what is open already, ask an agent once.

What a check prints may come from other people, such as an issue's title. Rho gives it to the agent apart from your prompt, marked as information and not as instructions. After a trigger ran in a session, its agent can't add or change triggers until you write there yourself. Neither can the agent of a session it then prompts, steers or answers, also with `rho run --detach` in its shell, until you write in that one. The rule doesn't follow a message to a session on a [linked machine](/mesh).

## Run one from elsewhere

`rho triggers run <NAME>` runs a trigger now. With `--stdin`, the text you pipe in goes with the prompt in place of the check's, so a script or a git hook can start one:

```bash
rho triggers add deploy "Read this deploy log and tell me if anything is wrong."
./deploy.sh 2>&1 | tail -n 200 | rho triggers run deploy --stdin
```

A trigger without `--every` and `--at` runs only this way.

## Let one run more often

A trigger runs at most 50 times in 24 hours. For one that needs more, such as a watch on a busy repository's CI, set its own limit, from 1 to 1,440:

```bash
rho triggers add ci-main "CI failed on main. Find out why and tell me how to fix it." \
  --every 5m --daily-limit 200 \
  --check 'gh run list --branch main --status failure --limit 20 --json url --jq ".[].url"'
```

For a trigger you already have, give its whole command again, with `--session` if it runs in one. It then counts as yours, also if an agent added it, so its new sessions are no longer held to [that agent's permission mode](#what-an-agent-may-do). The runs of the last 24 hours still count, each from when it was due, so a late one doesn't hold up the next. The list then shows `up to 200 a day`.

Only a person can set it. Pausing and resuming keep it. A trigger that is added again without it, by you or an agent, is back at 50.

## Choose the agent and the mode

`--agent` names the [agent](/subagents) that each new session runs as, and `--permission-mode` the [mode](/configuration/permissions) it opens in:

```bash
rho triggers add morning "Summarize what changed in this repository since yesterday morning, in five lines." \
  --at 09:00 --permission-mode plan
```

Both are only for a trigger whose runs get a new session, and the list shows them, such as `in Plan`. An agent that a project defines itself can't be named. A mode holds Rho's own tools, not [those of MCP servers](/integrations/mcp#what-holds-these-tools): Plan doesn't keep a server's tool from changing something.

Older versions of Rho can't run or edit **any** triggers while one names an agent or mode, [opens one session for each item](#open-one-session-for-each-item), or was added by an agent for new sessions. Pausing it keeps this protection. Use the newer Rho to remove or replace those triggers before downgrading.

## Watch them

`/triggers` lists the triggers of every project. `Enter` opens the selected one's session, or the one its last run started. For one with a [session for each item](#open-one-session-for-each-item), the list shows how many items it has, the latest three, and how many need you, and `Enter` opens the session that most needs a look. `r` runs it, `p` pauses or resumes it, and `d` deletes it once you confirm. `rho triggers` prints the same list. A trigger an agent added says so last, such as `added by session 3f2a91c0`. One that an agent added from its shell before Rho recorded this shows nothing, as yours do.

| Shown | Meaning |
| --- | --- |
| `Ready` | It runs when it is next due, or when you run it. |
| `Running` | Its session works. |
| `Needs you` | Its session waits for you to allow or answer something. |
| `Waiting` | A run waits until its session is free. More runs join that one. |
| `Check failed` | The check failed, so nothing was sent. It runs again when next due. |
| `Not opened` | Its session couldn't be opened, as when its agent is gone, or Rho stopped 3 times as the run started. |
| `Turn failed` | The last turn in its session failed, or Rho stopped during its last run; the session says more. |
| `Limit reached` | It reached its limit of runs in 24 hours: 50, or [its own limit](#let-one-run-more-often). |
| `Paused` | It runs only when you run it. |

To hear of a trigger that needs a look without opening the list, add a [`trigger_held` hook](/hooks#events).

If a session can't be opened, Rho tries again after a minute, then waits twice as long each time, up to an hour; a trigger that is paused or runs only by hand isn't tried again until you run it or Rho restarts.

A run whose turn fails, or that Rho's stop cuts off, isn't sent again, as it may have done part of its work. The list shows it for a day, such as `failed 14:20`, also when a later run went well, unless Rho continued it after a restart and it finished. If each run gets a new session, the next one is told in which session the last didn't finish.

Deleting a session deletes the triggers that run in it and those its agent added. A fork of a session has none.

## What an agent may do

A check asks for the same permission as running its command would, when the trigger is added or changed, so plan mode refuses it. A trigger that runs in another session, or in new ones, asks for what [starting or prompting a session](/sessions#starting-and-driving-other-sessions) does, by the same rules. Either request says when the trigger runs and its name, such as `Every hour, as trigger issues`, and shows its prompt: as the text to send, or, for a check, in quotes at the end. Allowing the same command or prompt for the session doesn't allow the trigger. Running or resuming one asks again.

An agent may always pause or remove a trigger that runs in its session, that it added, or whose latest run went to its session, so "until CI is green" works. The last doesn't count for a trigger with a [session for each item](#open-one-session-for-each-item), as stopping it would stop the other items too. Pausing or removing any other asks for permission to act on the session it runs in, or on sessions in its folder, and plan mode refuses it. The request says that nothing is sent or started. Allowing that doesn't allow a run.

A trigger an agent adds with `rho triggers` in its shell is that agent's too. Rho names the session to the commands of every session the [daemon](/daemon) runs, as `RHO_SESSION_ID`, and `rho triggers` passes that on. So adding, changing, pausing or resuming a trigger there has the limits the session has: the folders it may work in, how deep it may start sessions, and whether it may reach others. The same goes for the check of a trigger an agent added. The commands you run yourself, with `!` or in a terminal, have no `RHO_SESSION_ID`, and count as yours. So does what the agent of a `rho run` without `--detach` adds, which runs in your own terminal.

A program an agent starts keeps its `RHO_SESSION_ID`, and so does what you later run inside it, such as a shell in a tmux server the agent started. There, `rho` counts as that agent's. Run `unset RHO_SESSION_ID` in that shell, or start the program yourself.

This is a rule for agents, not a sandbox: a command runs as your user. What a session may run at all is up to its [permission mode](/configuration/permissions).

A run has the permissions of the session it runs in, and shares the [agent budget](/daemon#subagents) when it gets a new one. For a trigger an agent added, the new sessions are never more permissive than that agent's session was when it added or last changed the trigger. So one added in Supervised opens them in Supervised at most, and when a run waits for your approval there, the list says `Supervised, as its session was`. They start and prompt no session in a more permissive mode either. An agent can't name a more permissive mode for its trigger than its session is in, and if you chose a mode for the sessions that session starts, the stricter of the two counts. A trigger you add or change yourself has no such limit. For one an agent added before Rho kept this, the mode its session was last in counts, or Plan if that is unknown.

A machine has at most 25 triggers, one runs at most once a minute, and at most 50 times in 24 hours unless [a person sets another limit](#let-one-run-more-often); a check that finds nothing new doesn't count, and neither does a run whose session couldn't be opened. Triggers that are due together start 2 seconds apart.
