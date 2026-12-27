---
title: Daemon
---

Rho runs your sessions in a background process called the daemon. The TUI, your editor's `rho acp`, and other clients connect to it. When a client quits, the daemon keeps the session and its turn running, and any client can pick it up later.

There is one daemon per user and Rho home (`~/.rho`, or `$RHO_HOME`). Rho starts it the first time a command needs it, so you rarely manage it yourself.

## Commands

| Command | What it does |
| --- | --- |
| `rho daemon status` | Show whether the daemon runs, which machine it is, its version, its jobs, the other clients connected to it, and a pending update. Add `--json` for JSON. |
| `rho daemon start` | Start the daemon if none runs. Safe to run again. Add `--json` for JSON, which also reports a daemon that refused this `rho` over its protocol version ([Versions](#versions)). |
| `rho daemon stop` | Stop the daemon. Running turns stop and show as `interrupted`. With [the service](#service) on, it starts again within a minute. |
| `rho daemon service on` | Keep Rho running: start the daemon after a reboot or a crash ([The service](#service)). `rho daemon service off` undoes it. |
| `rho daemon restart` | Restart the daemon, for example after an update. Running turns stop, then continue once the TUI reattaches ([Updates](#upgrading-in-place)). |
| `rho daemon` | Run the daemon in the foreground. Same as `rho daemon run`. |
| `rho daemon serve --http <addr>` | Expose `rho-protocol` over HTTP WebSockets (`GET /ws`) for hosts that cannot use SSH ([Over HTTP](#over-http)). |
| `rho daemon token` | Create, list, or revoke bearer tokens for `rho daemon serve --http`. |
| `rho daemon bridge setup` | Have the daemon listen for Rho UI, keep it running, and print a pairing string once ([Bridge setup](/bridge)). `rho daemon bridge remove` undoes it. Pair more devices with [`rho machines pair`](/mesh#devices). |
| `rho daemon bridge pair <name>` | Deprecated, and removed in the next major release: use [`rho machines pair`](/mesh#devices). Rotates token `<name>` and prints its long-lived pairing string once ([`rho daemon bridge pair`](/bridge#bridge-pair)). |
| `rho daemon push setup` | Save your APNs key so the daemon notifies registered devices when a session needs you; `push test` sends a test notification and `push remove` undoes it, all without restarting the daemon ([Push notifications](/push)). |
| `rho attach <id>` | Follow a session's turn from the terminal ([Attaching](/automation-cli#attaching-to-a-daemon-session)). |
| `rho worktrees prune [--dry-run]` | Remove worktrees that are clean and merged ([Sessions in worktrees](#sessions-in-worktrees)). |
| `rho worktrees status` | Show each worktree's size and what a prune would free. |
| `rho worktrees delete <WORKTREE>...` | Delete worktrees and their uncommitted changes, after showing what each loses ([Deleting worktrees](/automation-cli#deleting-worktrees)). |
| `rho mcp serve` | Let another agent start and follow your sessions ([MCP server](/mcp-server)). |

`rho daemon status`, `rho daemon stop`, and `rho attach` never start a daemon. With none running, they print `rho daemon is not running` and exit with status 1.

`rho daemon status` also names the machine the daemon runs on, as `machine  workstation (<id>)`; `--json` reports it as `identity`, `{id, name}`. The id is made the first time a daemon starts in your rho home and kept in `~/.rho/daemon/identity.json`, so it stays the same across restarts, updates and a renamed host. The name is the host name up to its first dot, unless you rename the machine with `rho machines rename`, which saves it in that file. A daemon that can't read the file doesn't start; move the file aside and the next start makes a new id. A rho home copied to another machine brings that file along: delete the copy's `daemon/identity.json` before its first start there, so the two machines get different ids.

A daemon keeps a connection up with each machine linked with it, dialing the other's bridge whenever the two aren't connected, and takes the connections a linked machine dials through its own bridge ([Staying connected](/mesh#staying-connected)). Its log says when each linked machine comes online and goes offline. When it stops, and on Linux and macOS before its machine sleeps, it tells each linked machine it is connected to, which then lists it asleep or stopped rather than unreachable. The bridge hands the daemon each connection a linked machine dialed with a key the daemon mints each time it starts, in `daemon/reverse.key` in the rho home.

Stopping the daemon also ends the commands and background processes your sessions started, with [what those started](/tools-workspace/background-processes#what-ends-with-a-command). If the daemon crashes or you kill it with `SIGKILL`, those processes keep running.

On Linux and macOS, a stop or restart waits up to 45 extra seconds if rho is renewing a sign-in. The provider may have invalidated the old sign-in already, so the daemon saves the replacement before the next daemon starts. `rho run` and `rho workflow` give renewals the same time on exit. If the wait runs out, you may need to sign in again. With no renewal there is no extra wait. On Windows, renewals share the existing two seconds for shutdown.

If another process is renewing the same saved sign-in, rho waits up to 45 seconds for it instead of spending the same token twice. A turn stops waiting after 30 seconds. Check for a keychain prompt on the machine named in the message, then retry. If a daemon isn't responding, `rho daemon stop` stops its running turns too. It needs a working connection to the daemon. With a shared home, this protection requires file locks that work across machines.

After releasing its lock, the daemon normally exits within about two seconds and logs what it gave up. On Linux and macOS it can wait longer for other credential writes, for example while macOS asks whether rho may use the keychain. Once another daemon runs, it gives those up too, so that it can't replace a newer sign-in.

### Background processes and subagents a stop ends {#lost-processes}

The next daemon tells each session's agent which background processes and subagents the last one took from it, once. For a process, the agent reads that a stop or restart ended it, or, after a crash, that it may still be running and Rho can no longer read or stop it. A subagent never outlives its daemon. The agent reads which session holds what it did so far, where it can read it and let it go on with the `sessions` tool. A subagent on another runtime, such as Claude Code, has to be started again.

Work that had ended by itself just before, without the agent having heard, is told with its exit code or result.

- After a clean restart or update, even one that ran out of time to close every session, a lost task or subagent can start one turn in its session. That turn takes all the results from the restart together. A client that opens the session within the first [unload period](#unloading-idle-sessions), 60 seconds by default, finds it at work. After that the daemon opens the other sessions itself, one at a time.
- A lost service, such as a dev server, starts no turn: the agent hears of it with the session's next turn. So does an agent whose last turn you cancelled, or whose session you marked done. A turn the stop itself cut off is not a cancelled one.
- After a crash or `rho daemon stop`, lost tasks, lost subagents and their undelivered results start no turn. The agent hears of them with the session's next turn, whether you, another agent or Rho starts it. Opening the session or a later restart starts none for them either. If a daemon crashes before it can deliver the results from a clean restart, those wait for the next turn too.
- A session whose client takes no turns from the daemon hears of it with its next prompt, as does one whose client [held its results](/protocol#session-background-work).
- A session that started another may hear that the other one stopped, and then hear from it again once its lost task woke it.
- Workflow runs are not told this way.

## The TUI {#daemon-backed-tui}

`rho` opens the TUI as a client of the daemon. Things that work differently from Rho 2:

- Quitting the TUI leaves a running turn going. The exit message shows `rho --resume <id>`. Run it later to see the reply, even one that finished while the TUI was closed.
- You can open another session while a turn runs. The turn goes on, and [your unsent text waits](/sessions#leave-a-session) for you.
- A new session reaches the daemon with its first prompt. If you open `rho` and quit without typing, nothing is left behind.
- `/model`, `/permissions`, and the other settings commands change the current session. A change you make during a turn applies when the turn ends.
- A workflow or background process that a turn started keeps running after the turn ends. When it finishes, the daemon starts a new turn that gives the model the result, whether or not a TUI is open. A process started as a service, such as a dev server, starts no turn: its result waits for your next message, also when the idle session is [unloaded](#unloading-idle-sessions) before that.
- `Ctrl+T` lists every session with its state, in every project. From there you can answer approvals, send messages, stop turns, and open sessions ([Interactive TUI](/interactive-tui#all-sessions)).
- `/login` opens the browser on the machine where the TUI runs. Sessions use the new sign-in from their next prompt.
- You can't delete a session from the list while a client has it open, or while its turn or background work runs.
- After `rho daemon restart`, or an update the daemon picks up on its own, the TUI reconnects by itself, and a turn the restart interrupted continues. If the daemon stops instead, after `rho daemon stop` or a mise or Windows update, an open session says so and leaves it stopped. Once a daemon runs again, the TUI goes on with the session by itself; a turn the stop interrupted doesn't continue. Sending a message, or a command that reads the session such as `/context`, starts the daemon and goes on at once.

Launch flags work as follows:

- `--provider`, `--model`, `--auth`, `--reasoning`, and `--permission-mode` apply to a new session at its first prompt, and to a resumed session once it opens. A bare `--resume` refuses them.
- `--agent` with `--resume` or `--continue` must name the agent the session was saved as.
- `--config` is refused. Every session uses the config in your Rho home. Set `RHO_HOME` to use another one.
- A `--no-save` session exists only in the daemon's memory. Quitting the TUI cancels its turn, and a daemon stop or restart loses it. A message you send while the daemon is stopped then stays in the composer, and the TUI goes on in a new session.

With [`behavior.keep_cache_warm`](/configuration) on, the daemon keeps the provider's prompt cache warm whether or not a TUI is open, while a process started with `keep_warm` runs. The `process` tool offers `keep_warm` only on models Rho can warm: those of `openai` and of custom hosts with `api = "responses"`, for example, but not of [`openai-codex`](/providers/openai-codex), `xai` or `anthropic`.

## Sessions and jobs

The daemon tracks each piece of work as a job: a session's turns, a subagent run, or a workflow run. `rho daemon status` shows them, and the [list of sessions](/interactive-tui#all-sessions) those that matter now, by its own states. A job is in one of these states:

| State | Meaning |
| --- | --- |
| `idle` | Opened, no turn started yet. |
| `queued` | Waiting for a free agent slot ([Subagents](#subagents)). |
| `running` | A turn is under way. |
| `waiting_for_input` | The turn waits for an approval or an answer to a question. |
| `completed` | The last turn finished. |
| `failed` | The last turn failed. The job shows why. |
| `cancelled` | Someone cancelled the last turn. |
| `timed_out` | The last turn hit its time limit, such as `rho run --detach --timeout`. |
| `interrupted` | The daemon stopped before the last turn ended. After `rho daemon restart`, a TUI session's turn continues once the TUI attaches again ([Updates](#upgrading-in-place)). |

The daemon keeps every session's job, and the newest 1000 ended subagent and workflow runs. When it forgets an older ended run, it deletes the record and logs `forgot the oldest ended subagent and workflow runs beyond the newest 1000` with how many it forgot. A run that a kept job belongs to stays too. A run it forgot no longer shows in `rho daemon status`, but its session stays saved. A session opened only to look at it, that no job ran before, has a job while it is loaded. The job is kept once a turn runs or anything else is recorded on it. Otherwise it goes when the session unloads or the daemon stops.

A turn that waits for an approval or an answer waits until someone answers or cancels it. Rho never denies it because no client is attached. Any connected client can answer, and the first answer wins. The exception is a question whose model gave a fallback answer for every required question, unless you set [`[questionnaire] timeout_seconds`](/configuration#questionnaire-timeout) to `0`. Rho answers it with the fallback once the timeout passes (5 minutes by default), counted from when it becomes the session's oldest open request, which clients show first. The TUI does not open a subagent's question while no turn runs and you have a draft or a picker open, so such a question can still expire before you see it.

To follow a session from a terminal, use [`rho run --detach`](/automation-cli#running-in-the-daemon) and [`rho attach`](/automation-cli#attaching-to-a-daemon-session). Editors connect through [`rho acp`](/integrations/acp). Closing an editor thread leaves its session in the daemon.

Prompting or attaching to a saved session reopens it in its own workspace, whatever directory you run from. A reopen fails when:

- another program, such as a foreground `rho run` or Rho 2, has the session open
- a workflow node owns the session, since only the workflow that ran it can continue it
- a subagent's run, or a follow-up of it, is still writing the session
- the agent the session was saved as has changed or no longer exists

A finished subagent's session reopens like any other, so you can prompt it, for example with the TUI's `/resume <session>`. It stays under its parent in the list of sessions, and deleting the parent deletes it. While it's loaded, its parent's follow-ups of that subagent are refused, until the daemon [unloads](#unloading-idle-sessions) the session.

### Sessions in worktrees

A session can work in its own git worktree, so several sessions in one repository don't overwrite each other's edits. Ask for one with [`rho run --worktree`](/automation-cli#running-in-a-worktree), with `Tab` when you start a session from the [list of sessions](/interactive-tui#all-sessions), or with the `worktree` option of the [MCP server](/mcp-server)'s `new` tool.

The daemon creates a branch `rho/<repository>-<id>` and checks it out at `~/.rho/worktrees/<repository>-<id>`. The branch starts from your `origin` remote's default branch, fetched first, so it has the latest work even when your checkout is behind. Without an `origin`, or when the fetch fails or takes over 30 seconds, it starts from your current `HEAD`. Turn off [`git.worktree_from_remote`](/configuration#git) to always start from `HEAD`. The new branch doesn't track the remote branch, so a push never lands on it. The session's commands, edits, and project instructions use the worktree. The workspace must be inside a git repository, or hold some.

A workspace that is no repository but holds some, as clones side by side (`~/work/api`, `~/work/web`) or under `src/` (`~/work/src/api`), gets a worktree of the repositories you name, from those the daemon finds up to two folders below it, skipping hidden folders, symlinks, and repositories inside another; one that holds a single repository needs none named. A client names them as [`worktree_repos`](/protocol#methods), and an agent as a list in the `new` tool's `worktree`, such as `["api", "src/web"]`; a session started there without names, when the workspace holds several, is refused with their names, since a worktree of each of thirty repositories is gigabytes. They share one branch, `rho/<folder>-<id>`, and one folder, `~/.rho/worktrees/<folder>-<id>`, which holds each at the same place, so `~/work/src/api` is `~/.rho/worktrees/work-<id>/src/api`. The session works in that folder. What it finds in a project, the `AGENTS.md`, agents, skills, prompt templates, plugins and hooks, it takes from the folder you started it in, `~/work`, as a session there would and under the same trust: a hook runs in `~/work`, and only if you trust projects' hooks. Rho reads none of these that something writes to the new folder itself. A `rho run` you start yourself in the new folder doesn't know where it came from: it runs no project hooks, and reads the other files from the new folder. Workflows (`.rho/workflows`) aren't taken from `~/work`, and Claude Code reads its own settings, `.claude`, in the new folder. The agent is told which worktrees it has, on what branch, and to leave the originals alone. As in `~/work`, the ones in each repository don't apply to a session that works above them. Each repository's branch starts from its own `origin`, as above: they all fetch at once, within one 30-second limit, then check out at most 8 at a time. Two checkouts of one repository, such as `~/work/rho` and a worktree of it at `~/work/rho-feature`, can't both be named: each would make the same branch. If one can't be added, the daemon starts no more, removes those it tried, with their branches and any files a hook left there, and the folder, and the session doesn't open. If the session then fails to open, as when its agent has a mistake, the daemon removes the worktrees and branches it added, and the error names any it could not.

`rho daemon status` lists the worktrees of the daemon's sessions:

```text
  worktrees    rho/api-3fa2c1d0 /home/me/.rho/worktrees/api-3fa2c1d0
               rho/api-91bd22aa /home/me/.rho/worktrees/api-91bd22aa (stale)
```

The daemon removes a worktree once its session has sat unused for a day, no other session has worked in it for a day, the worktree has no uncommitted changes, ones hidden from `git status` included, and your checkout or the remote's default branch already has its commits. It keeps the branch, and it recreates the worktree if you reopen the session. It cleans up other worktrees under `~/.rho/worktrees` the same way, such as one from a foreground `rho run --worktree`, once no process works in it. Worktrees it can't remove are marked stale after 14 days. `rho worktrees status` shows what each one takes on disk. [Cleaning up worktrees](/automation-cli#cleaning-up-worktrees) covers the rules and `rho worktrees prune`, and [`rho worktrees delete`](/automation-cli#deleting-worktrees) deletes one a prune keeps, uncommitted changes included. If the daemon ends partway through removing or deleting one, the next one finishes it or puts the worktree back.

A folder in `~/.rho/worktrees` that isn't a worktree itself but holds some, of one repository or several, counts as one: the daemon removes it when every worktree in it could go and it holds no other files, and otherwise keeps all of it and says which worktree is the reason. `rho worktrees delete` says what is lost by worktree. If the folder was a session's, reopening the session brings back every worktree in it whose repository was there when it went. When one can't come back, for example because its repository moved, the session doesn't open and the message says why. The worktrees already back stay, and opening the session again adds the rest.

To open a worktree session from a TUI started anywhere, select it in the list of sessions (`Ctrl+T`) and press `Enter`. The TUI moves into the worktree. You can also run `rho attach <id>`.

#### Programs a repository's own git settings name {#worktree-programs}

A repository's own git settings, those in its `.git/config`, can name programs that git then runs: a filter such as git-crypt's, Git LFS when it's set up for that repository alone, an SSH command, a credential helper, or hooks. When you ask for a worktree yourself, from the TUI or with `rho run --worktree`, git runs them as in your terminal. For a worktree that an agent, a script on the MCP server or a linked machine asks for, and for one the daemon adds back, git runs only the programs your own settings (`git config --global`) name:

- **A filter it needs to check out the files**: the worktree isn't added. The error names the program and the `git worktree add` command to run yourself, after which a session can open there.
- **A program it needs to fetch**, such as `core.sshCommand` with a key for that repository: the fetch is left out, and the branch starts from your current `HEAD`.
- **A `post-checkout` hook**: the worktree is added without it. The `agent` tool's result says so.

Setting the program up in your global settings, as `git lfs install` does, keeps all of this working: for a key per host, use `~/.ssh/config`. A session in Bypass runs them all. So does one that [trusts projects' hooks](/hooks/protocol#trust), but only for the repository it's opened in, and only when its settings are in the `.git` folder at the top of that checkout: not in a linked worktree, a submodule, or the repositories of a folder. That setting covers every project on this machine, so for one repository, add the worktree yourself instead. For a session that a [linked machine](/mesh) starts, Bypass doesn't count: only that trust, set on the machine that has the repository, does.

### Forks {#forks}

A client can fork a saved session to ask about it on the side, with [`rho/session/fork`](/protocol#methods). The fork starts from the session's conversation as last saved, which a turn under way saves at every step, and nothing it does reaches the session. It runs as the session's agent with its model, tools, and added directories, so its requests start the way the session's do and a provider's prompt cache can serve the shared part.

The session may still be working in the same workspace, so a fork opens in `supervised` mode: it reads freely, and asks before it edits a file or runs a command. A session in `plan` mode forks in `plan` mode, which edits nothing either and keeps the session's tools the same. The fork's first turn also tells the model it's a side chat that must leave the workspace alone. Switch the fork to another mode if you want it to act.

Forks don't show in `rho sessions` or the list of sessions, and deleting a session deletes its forks. A fork can't be forked again, and neither can a subagent's session, a workflow node's, or one switched to another agent with `/agent:`. A session whose worktree the daemon removed forks again once you reopen it, which restores the worktree; the same goes for reopening a fork of it.

### Subagents {#subagents}

Subagents run in the daemon as jobs of their own. Follow one with `rho attach <job id>`. Its questions go to the session that started it.

A [Claude Code](/subagents/claude-cli) or [Antigravity](/subagents/antigravity) subagent shows its run as a session too: its prompt, text, reasoning, tool calls and context use, so `rho attach` and clients follow it as they follow a Rho subagent. The agent keeps its own conversation, so the session's file holds only the run's prompt and reply, for listings and search, and names the run: attaching once the run ended, after a daemon restart too, replays what the run showed from the run's attach journal. That needs the session's file: a run whose parent session is not saved, as under `rho run --no-save`, saves none, so it shows only while it runs. Deleting the session that started the run deletes its session and journal with it. Nothing can prompt, fork or resume such a session, and a rho before 3.10 exports it but will not open it.

Claude Code's own subagents, which Claude starts with its Task tool, run as jobs of their own too when its adapter speaks ACP v2, as claude-agent-acp 0.114 does: in a [Claude Code session](#external-agent-sessions), unless it runs an [agent of Rho's](/subagents/claude-cli#leads-and-workers) whose `tools:` leave out `agent`, children of the session's job, and in a Claude Code subagent a session's `agent` tool started, whose agent definition declares a bare `Task` or `Agent` in its `tools:`, children of that subagent's job (a workflow's agent nodes keep them off), in both cases with the `child` role `runtime`. Rho turns Claude's `Task` and `Agent` tools on only there, so that the job shows the subagents they start, and only where Claude loads no Claude settings or runs in Bypass, since an agent definition in your settings could run a subagent in a looser mode than its parent's; elsewhere, and outside the daemon, they stay off. Each shows its prompt, text and tool calls as a run of its own, from the task Claude gave it until it goes idle, with its reply, in its parent's workspace and permission mode; it takes no slot of the budget, since its parent holds one. Claude owns its conversation, so nothing can prompt, cancel or resume it, and its session shows only while it runs; attaching once it ended replays its attach journal, which deleting the session it works for deletes. A Claude subagent's own subagents are child jobs of that subagent's job in turn. Any still working when the session's turn or the delegated run ends is stopped then.

All subagents, workflow agent nodes, and sessions started by agents or by [linked machines](/mesh) share one budget, `agent_concurrency` in your config, 10 by default and `"unlimited"` for no cap, across all your projects. Work beyond the budget waits as `queued` and shows its place in line. Claude Code subagents also have their own limit of 2, set with `RHO_CLAUDE_AGENT_CONCURRENCY` in the daemon's environment. A change to `agent_concurrency` applies at once.

### Sessions a Claude Code, Antigravity, Devin, or Kiro agent runs {#external-agent-sessions}

A daemon session can run on [Claude Code](/subagents/claude-cli), [Antigravity](/subagents/antigravity), [Devin](/subagents/devin) (in Devin Cloud, through `devin acp --cloud`; a preview, not yet proven against live Devin Cloud in this release), or [Kiro](/subagents/kiro) (through `kiro-cli acp`; a preview, not yet proven against real Kiro) instead of Rho's own loop: name the `runtime`, `claude-cli`, `antigravity`, `devin`, or `kiro`, in [`rho/session/new`](/protocol#session-runtimes), or in the `sessions` tool's `new`. The session runs as that runtime's built-in agent, whose id is the runtime's name, unless you also name an `agent` of Rho's: Claude Code runs one such as `lead` from [the same definition](/protocol#session-runtimes). Your own agents on those runtimes run through the `agent` tool only; naming one as a session's `agent` is refused with `AgentNotForSessions`, and `claude-cli`, `antigravity`, `devin`, and `kiro` are reserved ids. [`rho/runtime/list`](/protocol#session-runtimes) says which runtimes your machine can run, and [`rho/runtime/install`](/protocol#installing-a-runtime) installs a missing Claude Code adapter. Each turn is one run of the agent, in a process of its own that ends with the turn. The first turn starts the agent's own session, and every later turn resumes it, after a daemon restart too, so the agent keeps the conversation. The agent must support resuming its sessions; `claude-agent-acp`, `agy`, `devin`, and `kiro-cli` do, and a turn of one that doesn't fails and says so.

The agent keeps its own system prompt, and Rho adds its built-in agent's instructions to it: that a person follows the session in a Rho client, how to write for one (Mermaid, math, images, file paths), and the `AGENTS.md` files the agent doesn't read itself. That is always your `~/.rho/AGENTS.md`. Claude Code also gets the project's files when the session doesn't load its project settings, as in Supervised and in Plan when you opened the session. Antigravity reads the project's files itself. agy takes the instructions with each turn. Devin takes no system prompt, so Rho sends the instructions, with the project's files, ahead of the session's first prompt, and its session keeps them. Kiro takes the instructions with each turn, as agy does, and reads the project's files itself only in Bypass. Claude Code keeps the system prompt its session started with, so when the instructions change, because an `AGENTS.md` file or Rho did, the next turn sends them ahead of your prompt. When Claude Code compacts its own conversation, the session shows a notice. If its instructions had changed by then, Rho sends them again in the same turn, or with the next prompt if the turn ends first, since the summary may have dropped them. An agent of Rho's running there, such as `lead`, is also told to reread the files its instructions name, such as its brief.

The session lists the slash commands its agent names, such as Claude Code's `/compact`, `/context` or `/code-review` and your own custom ones. An agent names them only as a turn starts it, so a new session lists none before its first message; the session's folder keeps the last list for a reopen. Left out are the ones that would change what Rho's own settings show (`/model`, `/effort`, `/fast`, `/config`, `/autocompact` and `/output-style`) and internal ones, whose names start with `__`. An agent runs a command only when the prompt is nothing else, so Rho sends one alone, also a left-out one that a client sends, such as `/effort high`: changed instructions, waiting background results, a client's added context and Devin's note about your workspace go with the next message instead, and nothing is sent into a command's turn. In the terminal, `/model`, `/config` and `/fast` stay Rho's own. A command that starts a long piece of work, such as `/code-review`, therefore runs without them. During a turn the terminal keeps a listed command in the message box, even across several lines. It can still steer an unlisted name as text. The first prompt of a conversation always carries what the agent needs from the start, so a command there may be read as text. A command another session sends is text too, since it says who sent it.

Clients follow the session as they follow any other: its prompts, text, reasoning, tool calls, the agent's own plan (a `plan` event, as a Rho session's plan) and how each turn ended. Its file holds each prompt and reply, for listings and search, and its folder holds the agent's status and attach journal, which a reopen or an attach after a restart replays. Cancelling a turn cancels the agent's. A turn's budget, queueing and time limit work as for other sessions.

The agent runs its runtime's default model, or the one `rho/session/new`'s [`setup.model`](/protocol#a-session-s-setup) names, which rho 3.30 and earlier ignore, in the permission mode your config sets when the session opens, or the one `rho/session/new`'s `permission_mode` asks for. You can change its mode, and its model, of its own provider (`claude-code`, `antigravity`, `devin`, whose models are its `devin_version` values, or `kiro`), with [`rho/session/configure`](/protocol#methods). The change applies from the next turn, whose process starts on it, and the session keeps it in its folder, so a reopen or a daemon restart keeps it too. The agent refuses a model it doesn't offer as that turn starts. The agent's own session options, such as the `platform` of a Devin Cloud VM, are set when the session opens, from the `sessions` tool's `options` or `rho/session/new`'s `runtime_options`, and can change until a turn's prompt first reaches the agent, which opens the agent's session on them; after that a change is refused, as the session has already started ([runtime options](/protocol#runtime-options)). Only modes the agent's runtime can enforce are offered. Devin runs every tool on its own cloud VM and asks no permission, so a Devin session runs only in Bypass, and opening one in any other mode fails, so a client asks for Bypass when the config's mode is another; Rho serves it no tools. Its VM sees only what your workspace has pushed, so a Devin turn, or a Devin subagent's run, starts only on a clean checkout of a branch whose commit is on a remote branch Devin can fetch, on a remote such as GitHub rather than a local path or branch: its upstream, or any, as for a branch just made from one, such as a session's worktree; otherwise it fails before Devin starts and says what to do, as ``push `main` first``. A new Devin session opens on the workspace's repository, as Devin's `repos` option lists it, and a turn in a repository the Devin organization doesn't list fails before its prompt until it is connected in Devin or the session's runtime options set `repos` to `""` ([Devin](/subagents/devin#what-a-run-needs)). Each prompt tells Devin the repository, branch and commit to check out, to run everything on its own VM, and to end its turn with its result. A cancel ends Devin's turn but not the commands that turn started on its VM, so Rho then sends Devin one more prompt that asks it to stop them, and the turn or run ends once Devin took it, or after 3 seconds; either way it says what happened. Devin runs that turn on its own. Devin sends a question it asks you only after its turn ended, so the turn waits for the question, and for the turn your answer starts, as long as it is with you and otherwise up to 10 seconds; a run nobody attends answers it cancelled. A workspace in no git repository has nothing to push, so Devin is told none of it reaches it. A reopen runs the mode the session keeps, and fails if the agent's runtime refuses it now, as when nobody attends a session you set to Supervised, rather than run in a looser mode. What only Rho's own loop does is refused rather than ignored, with `EngineUnsupported` naming the [capability](/protocol#what-a-session-s-runtime-can-do): changing its reasoning, reloading its hooks or MCP servers, its context and other reports, its conversation tree, and forking it. Steering its running turn, with text and images, needs its adapter to speak ACP v2, as claude-agent-acp 0.114 does and Antigravity's `agy` does not, or its agent to have a method of its own for it, as Kiro has ([steering such a session](/protocol#what-a-session-s-runtime-can-do)). A turn whose agent cannot resume the conversation fails as `conversation_not_restored`, and a client can offer a new session instead.

A session you open yourself, which no other session started, is attended: what the agent asks a person reaches you as the session's [input requests](/protocol#answering-a-turn-s-requests), which any client answers. In Supervised, Claude Code asks before each tool outside its own read-only set, and each ask shows as an approval from the agent naming the tool call (`source` `external_agent`, `operation` `agent_tool`). Rho answers the agent `allow_once` either way, so nothing is written into Claude's settings; an allow for the session is kept by the daemon, for the tool call's exact title ([Kiro's differ](/subagents/kiro#permission-modes)), while it has the session loaded; a tool call without a title asks every time. In Plan, Claude's `ExitPlanMode` shows as a plan approval into Supervised: approving it moves the session to Supervised for the rest of the turn and later turns. Its plan is the one in Claude's messages before it, which the approval names when Claude's request carries none. Claude's `AskUserQuestion` shows as questions, and your answers go back to it; Rho offers the agent forms only in an attended session, so an agent nobody attends never waits on one. Attended Claude Code sessions load no Claude settings files in Supervised or Plan, so no allow rule of yours approves a tool before you see it; their deny rules and hooks don't load either, though org-managed Claude policy still applies. That is deliberate: you are asked before each tool there anyway, so a deny rule adds little, and loading your settings files would bring their allow rules back with them. Their declared `tools:` don't run unasked. Allow edits is held for Claude Code until tested, and Auto keeps answering every ask itself. A session another session started stays unattended: the agent's runtime answers its asks as it does for a subagent, and Supervised is refused. One started on Claude Code as an agent with `starter_hears: reports`, such as `pr-worker`, is attended instead, so it takes Supervised, and its approvals wait in its own session for you, not its starter. A permission mode chosen for the sessions a session starts applies to such a session as it opens, unless its `rho/session/new` names one; one the agent's runtime refuses, as Supervised in an unattended session, fails the open rather than run in a looser mode. It takes text and image prompts (as long as the agent advertises ACP image prompt support), and no client MCP servers, client system prompt, or leaving out tools or the system prompt. Claude Code also takes [added directories](/subagents/claude-cli#added-directories) as it opens, from Rho 3.30 on; Antigravity, Devin, and Kiro refuse them. It must be saved. The daemon starts turns of its own in a Claude Code, Antigravity, or Kiro session only when the client that opened it takes them (`idle_wake: turn`, as the terminal UI does): to deliver background results of the tools Rho serves the agent, below, and to continue a turn a daemon restart interrupted. Each is one run of the agent, as your turn is. A continuing turn sends the agent a note that the restart cut its turn short, or, when the restart came before the agent got your prompt, that prompt, which the session already shows; either way clients see the daemon's notice, not a message of yours. Without `idle_wake: turn`, a turn a restart interrupted stays `interrupted`. In a session that reports to its starter, the daemon starts turns to deliver results whatever its client takes, but continues one a restart interrupted only when its client takes daemon turns; otherwise its starter hears of it.

A Claude Code session also gets some of Rho's own tools, which Rho serves over the agent's connection as the MCP server `rho` (`mcp__rho__<name>` in Claude): `questionnaire`, `process`, `agent` and `agents`, `sessions`, `workflow`, `rho`, `skill`, the browser tools, `link_pull_request`, `unlink_pull_request` and `list_session_pull_requests`, `fetch_content`, and `get_search_content`, as far as your config leaves the session each of them, and `ui` when the client that opened the session draws [A2UI surfaces](/protocol#surfaces). The tools that run commands or start agents or sessions (`process`, `agent`, `agents`, `sessions`, `workflow`, and the browser tools) are served only when the session's agent definition lets Claude run any shell command, with a bare `Bash` in its `tools:`, `get_search_content` only with a bare `WebFetch`, and `fetch_content`, which also reads GitHub signed in with your token, only with both. The built-in `claude-cli` lists both; `Bash(git *)` or no `Bash` leaves the first group out, so the session never gets more through Rho than its definition grants. A session that runs an [agent of Rho's](/subagents/claude-cli#leads-and-workers), such as `lead`, is served only the tools that agent's definition lists, within the same limits, and `report_to_starter` when it reports to its starter. Claude keeps its own files, shell, web search and todo list, so Rho's stay out, as do the tools only Rho's loop uses (`codemode`, `tool_search`). `watch_pull_request` and `unwatch_pull_request`, whose news needs a turn the daemon starts, are served only when the client that opened the session takes those turns (`idle_wake: turn`), or when the session reports to its starter, as for a Rho session. `sessions` has no `recall`, since Claude compacts its own context. Each call runs as the session's own tool call, in the session's permission mode and under your Rho [hooks](/hooks), as a Rho session's calls do: an approval it needs shows as an approval from that Rho tool (`source` `built_in_tool`), and a question it asks as the session's question, both naming Claude's tool call, and the call waits for your answer. An allow for the session holds while the session stays loaded in the same mode. When you approve Claude's plan, the calls it makes after that run in Supervised for the rest of the turn, as Claude does, and so do the subagents they start. Each call shows in the session as the same card a Rho session's call of that tool shows, under Claude's tool call id, in place of Claude's own card for it, and the session's journal keeps those cards, so a client that attaches later, after a daemon restart too, sees them as they went out. The card shows the call's progress and result as a Rho session's does, and once the call ends, what it started or acted on: an `agent` call's subagent, a `process` start's terminal while the process runs, and the session a `sessions` call names. Once the session unloads or the daemon restarts, its processes have ended, so a client that attaches then sees no terminal. A call Claude ends before Rho ran it, as one it cancelled, shows Claude's own card instead, closed, and one Claude never ran by the end of its turn shows interrupted. A `ui` call shows its surface in the call, as in a Rho session; with `wait` it returns the action you take on the surface in a client that draws surfaces, and is refused while no such client follows the session. An action on a surface no `ui` call is waiting on reaches Claude as a background result, as below. The A2UI Express notation is long, so neither `ui`'s description nor the instructions Rho adds hold it: they tell Claude to read it from a `ui` call with `notation: true` before its first surface, and again once it is no longer in the conversation, as after a compaction. After a reopen, the session's surfaces come back from the journal: they take actions, and a later `ui` call can update them. The instructions Rho adds tell Claude how to use the tools and list the skills `skill` loads. The results of background work Claude starts through these tools (a subagent finished or asking for action, a process exited, a workflow run done, an action on a surface) reach Claude by themselves, framed as Rho's background results rather than as your words: while a turn runs, Rho steers them into it, or sends them as a follow-up prompt as the turn ends when the steer can't land; once the turn has ended, they go ahead of your next prompt. Each batch shows in the session once, as the same cards a Rho session shows for them, and the journal keeps those cards. A batch is spent only once it reached Claude, so results a turn ended before taking wait for the next turn. Results that arrive while the session is idle wake it when the client that opened it takes the daemon's turns (`idle_wake: turn`), as a Rho session's do: the daemon starts a turn of its own, with no prompt of yours, which sends Claude the results ahead of a short note that they landed while it was idle. Clients see no user message for that turn, only the results' cards, as for a Rho session's delivery turn, and a reopen replays it the same way; once Claude got the results, the session's file saves them as the turn's user message. A turn that fails before Claude got them saves nothing, and the results wait for the next turn. Such a session also hears of the turns its `sessions` calls start in other sessions, which wake it when they end or ask a question, and gets the news of the pull requests it watches, which reopens it after an idle unload as it would a Rho session. Otherwise the daemon starts no turn for them: results that arrive while the session is idle wait for your next prompt, and Claude can still check with `agents` or `process` first. The tool descriptions and the instructions Rho adds tell Claude which of the two applies. A served subagent's questions reach you as the session's input requests, as a Rho session's subagents' do; its approvals don't, since it runs unattended: in Auto its classifier decides them, and other modes deny them. While that work runs, the session stays loaded and counts as running work for a daemon upgrade and for deleting the session. A finished result, or a subagent's message, that waits for a turn counts too when the daemon will wake the session to deliver it, until a wake turn that could not deliver it makes the daemon give up waking for it; otherwise it doesn't, since nothing would start that turn: an idle session can unload before its next prompt. The result of a process or a subagent still waits for that prompt then; a workflow run's result, an action on a surface or a subagent's message goes with the session.

An Antigravity session gets the same tools, under the same rules, through a stdio MCP server instead, since `agy` takes no MCP server over its connection: each turn declares the server `rho`, which agy starts as `rho __session-tools`, and which only relays agy's MCP to the turn's own endpoint, a socket in a fresh private folder under the system's temporary folder (a named pipe on Windows) that only your user can reach and that goes away with the turn. The relay must first present the turn's 256-bit token, which the declaration hands it in its environment; the turn closes any other connection. agy names the tools `mcp_rho_<name>`, and the session's agent file lists the server, so its agent sees them. `agy` keeps an MCP result of at most 10 KB in the conversation, so `ui` returns the A2UI Express notation, which is longer, in parts: each says how to get the next, with `part`. `run_command` in the definition's `tools:` counts as `Bash` does for Claude, and `search_web` as `WebFetch`. agy asks before each MCP call, and Rho approves that ask itself, since Rho's own policy then decides the call in the session's mode. agy sends no tool call id with an MCP call, so each call's card replaces agy's own card for the oldest call of that tool agy announced with the same arguments, has not ended, and no other call took; with none such, the oldest of that tool's. agy cuts every MCP call off after three minutes, so a call still running after 150 seconds answers that it is still running, with an id, and keeps running, with its card; Rho's `await` tool, which only sessions on this stdio server get, waits up to 150 seconds more for it and returns its result, or the same answer again. The turn's end stops such a call, as it stops every call, and its card then shows interrupted. One turn of the session can hold more than one of agy's own, as when background results go to agy as a follow-up prompt, so the answer tells agy to call `await` until it returns before ending its turn, since a call left running then may be stopped. A call that ended stays awaitable until the turn ends. Rho keeps at most 16 such calls running at once, and a call past that answers so; calls that ended don't count. agy doesn't take steers, so background results that arrive while a turn runs go as a follow-up prompt as the turn ends.

A Kiro session gets the same tools through the same stdio server, `await` included. A Kiro definition lists no tools, so none is left out for that: the permission mode decides, as for Kiro's own tools. In other clients' recordings Kiro keeps a tool result of up to 30,000 characters, so `ui` returns the A2UI Express notation in one part. Kiro takes a message into its running turn, so background results that arrive while a turn runs go to it then.

### Sessions other sessions start {#sessions-other-sessions-start}

An agent can start other sessions with its `sessions` tool. Each started session gets no more permissions than the turn that started it, whoever prompts it later. Its turns use the same budget as subagents.

The `sessions` tool opens a session as a client that takes no daemon turns (`idle_wake: never`) would, so its prompts wait for the work they start and it has no [pull request](#pull-requests) tools. When the tool prompts a session that isn't loaded, the session reopens with the [setup](/protocol#a-session-s-setup) it last opened with, in the prompting session's environment and with no more rights than the prompt has. So a session your app opened with `idle_wake: turn` keeps its tools once you close it, and its prompts end while their work runs on: the prompting session is told when that turn ends, and not of the turns the daemon then starts for the work's results. MCP servers the app brought aren't saved, so a session that had some can come back without them. A session started as an agent whose definition sets `starter_hears: reports` ([definition schema](/subagents/definition-schema)) runs as one whose client takes daemon turns (`idle_wake: turn`) does, whatever its client asked: its prompts end while their work runs on, and the daemon wakes it for that work's results, for news of the pull requests it watches, and for the turns it starts in other sessions. So it can carry its own pull request and the sessions it starts with no client attached. Its file decides this on every open, so it keeps those turns when pull request news reopens it after an idle unload, and when a prompt reopens it, after a daemon restart too. It reports to the session that started it rather than tell it of each turn, as below. Since such a session may be in a turn of its own at any time, a `prompt` to it may join that turn rather than start one, as it may any session's ([Prompting a busy session](/sessions#prompting-a-busy-session)). A prompt that reopens it, after an idle unload or a daemon restart, starts its turn before any the daemon would start, and that turn takes the notices and results waiting for the session. A session you open or fork yourself as such an agent runs as its client asked.

A message one session sends another with `prompt` is marked as that session's, not yours. Clients are told which session sent it and its title as it was then ([who wrote a user message](/protocol#who-wrote-a-user-message)), live and on every replay. The model reads it with a line of its own under the date stamp, `[from session <id> (<title>)]`, or `[from session <id>]` while the sender has no title, so agents need not label their messages. A session on [Claude Code, Antigravity, or Kiro](#external-agent-sessions) reads the same line, but its clients are not told who sent the message. A command sent as a prompt, such as `/compact`, shows as yours. A prompt from your own client stays yours, even one that names a sender. A message saved before rho marked senders stays unmarked, except rho's own: the note a restart's turn begins with and a background result, such as a session notification, are marked as rho's.

The TUI shows such a message as a one-line card, `↳ <sender> · <first line>`, where the sender is the session's title as it was then, or its short id. Click the card, or press `Ctrl+O` while it is the latest card, to see the whole message and the session that sent it. A message rho wrote shows the same way as `↳ rho · <first line>`, and a reopened session shows the note a restart's turn began with as the notice it showed live.

When a turn the agent started with its `sessions` tool (`new` with a prompt, or `prompt`) ends, or asks a question, the agent is told: at its next turn boundary if it is in a turn, or else in a turn the daemon starts in its session. Only a session the daemon takes turns for is told: one whose client takes daemon turns (`idle_wake: turn`), or one started as an agent with `starter_hears: reports`, as for [pull requests](#pull-requests). The notice tells the agent whose call started the turn, and one whose `prompt` joined it while it ran, two sessions at most: any other turn you, another session, or the daemon starts in that session tells nobody, unless the session reports to its starter, as below. A turn's end needs no reply, and the notice says so. Approvals, and questions only you can answer, such as an MCP server's request for input, tell nothing. A question is told as it opens, and never again; its notice stays until the agent takes it, so it may arrive after someone answered the question. The notice names the session, its title, how the turn ended or the question it asks, and quotes the final answer, labelled as that session's output; like a subagent's result notice, it is cut to 16 KiB. Notices for several sessions are taken together: the latest one per session, and every report, as below. Together they stay within those 16 KiB: a short text is quoted whole, and long ones are each cut to a share of the rest, and any there is no room for are counted, for `sessions read` to show. While a turn it started runs, even one that waits days for an approval, the agent's session stays loaded and active, and a `sessions wait` on the agent's session reports it not done. A notice that a delivery turn could not take, as when that turn failed, waits for the agent's next turn. The end of a turn is kept on the started session's job until a turn of the agent takes its notice: should the daemon restart or upgrade, or the agent's session unload, first, the agent is told again once a client that takes the daemon's turns opens its session, or once a prompt reopens a session started with `starter_hears: reports`. A question's notice is not saved. The agent may be told of a turn a `sessions wait` already returned.

A session started as an agent with `starter_hears: reports` tells the session that started it only what it reports, whoever started its turn. Another session whose `prompt` started or joined a turn of it is told how that turn ended, as of any session's, but never as a report; the session that started it is told once, as it would be had it prompted the turn itself. Its `report_to_starter` tool marks the turn under way as reporting `done` (its whole task is finished), `needs_decision` (it can't go on without a decision its starter or a person makes), or `blocked` (something it can't fix stops it), and the message the model writes next, once it calls no more tools, is the report: when that turn ends, its starter is told, with a notice labelled `Done`, `Needs a decision`, or `Blocked` that quotes the report. A result of background work that arrives once the tool was called waits for the session's next turn, so the starter hears the report right away. A steer that arrives then is taken in the same turn, after the report, and what the session says of it is not told; if the session reports again in that turn, both reports are told, in order. A `prompt` of its starter's that joins the turn asks for more: a report made before it doesn't answer it, so that report is told and the session still owes one. A turn that answers without calling the tool tells its starter nothing, unless the provider's content filter stopped the answer, which its starter is told; so a session that works through many turns, as it is woken for its processes, its pull requests and the sessions it starts in turn, wakes its starter once, when it has something to say. A report cut off at the model's output limit, or refused, reads as cut off or refused, and one the session wrote nothing for as missing; a `done` left blank does not mark the session done. A turn that ends any other way, failed, cancelled, timed out, out of steps, or interrupted, is told as it is, after any report it made first. If it made none, that notice stands for its report: the session owes its starter nothing more until its starter prompts it again. Every report is told once, in order and with its own text, however long its starter is busy and whatever the session does next: each stays on the session's job until a turn of the starter takes it, through later turns, an unload of either session, and a daemon restart. Only a daemon that dies, rather than stops or restarts, in the middle of the reporting turn loses the notice: the starter is then told that the turn was interrupted, and `sessions read` still finds what the session wrote. Other notices of the session, such as a question or a turn that failed, give way to its next notice. Until it reports, the session owes its starter word of its work: the starter stays loaded and active, and so does the session, between turns too, so a pull request it watches, or a [trigger](/tools-workspace/triggers) that runs in it on a schedule, can wake it to report. A schedule has no end, so a session that lives by one should report `done` once it is set up: from then on both unload between runs. Should it stop, with no turn under way, nothing left that would wake it, no pull request watched, and no trigger on a schedule, after a turn that answered without a report, its starter is told it `Stopped without a report`, quoting that answer, rather than wait on it for good. Once it reported, a later turn that answers without a report tells nothing and owes nothing, until its starter prompts it again. What the session owes is kept on its job across a daemon restart. As the starter's session opens again, it is told once of each session that owes it word and no longer works on it: `interrupted` when the restart cut its turn short, or `Stopped without a report`, quoting its last answer, when the restart stopped it between turns. So a lead hears once of each workstream a restart stopped, and nothing continues on its own until the lead prompts it again, or news of a pull request it watches wakes it. A stop stays on the session's job until a turn of the starter takes its notice.

A session that already reported owes its starter nothing, and news of a pull request it watches wakes it, after a daemon restart too. News can't wake one [the daemon can't open by itself](#pull-requests), such as one last opened by an earlier rho. So when the daemon starts, it notes each session started with `starter_hears: reports` whose last turn completed. When the starter's session opens again, it is told once of each such session that isn't loaded, that nothing else wakes, and that watches a pull request no read has found merged or closed. The notice is labelled `Daemon restarted` and names those pull requests, so the starter can prompt the session to carry on. If the starter is also told something else about that session, such as a stop above, it gets only that notice. Nothing continues on its own. A session records whom it reports to when it opens, so one last opened by rho 3.12 or earlier isn't named until it opens again.

A session on a [linked machine](/mesh) tells a session here the same: how a turn it started or prompted there ended, what it reports to the session here that started it, or that it stopped without a report, and the questions it asks its starter. The other machine's daemon keeps what its session owes on that session's job, as here, and hands each notice to a durable list of what it owes this machine, which it sends whenever the two are connected; this daemon keeps each notice it took until a turn of the session it is for takes it, so each is told once across dropped links and restarts on either side ([Hearing from the other machine](/mesh#hearing-from-the-other-machine)). A session here waiting on a turn there stays loaded and active until it hears, until this daemon restarts. When either machine unlinks the other, each session here still waiting on a session there is told once that it is `detached`.

The starting session can answer a started session's questions with the tool's `answer`. It can't answer that session's approvals, plan approvals, or MCP servers' requests for input, which wait for a person. You can still answer a question first from any client, and the first answer wins.

A question a session is told of is held by that session, and clients show it as asking that session. When a turn of the holder ends without answering it, the question goes up a level if the holder is a session started with `starter_hears: reports`: the session that started the holder now holds it, may answer it, and is told of it, with what the holder last said. So in a lead, orchestrator, and workers tree, a worker's question the orchestrator settles never reaches the lead, and one it can't settle reaches the lead, which answers it or asks you. Otherwise, as for a session you opened yourself, the question comes to you.

A session started with `starter_hears: reports` asks its own questions without waiting: its `questionnaire` call returns at once, its turn ends, and the answer reaches it in a later turn the daemon starts for it, as a background result. No turn waits on the question, so nothing below the top of a tree holds a turn open on a person. Until the answer comes, the session stays loaded and its starter keeps waiting on its report; a question with fallback answers still times out as above. The question, who holds it, and an answer no turn of the session took yet are kept on the session's job. A restart stops such a session while it waits, whether its turn had ended or still ran: its starter is told so as it loads, naming the question, and once the starter prompts it again, the question opens again under the session that held it, which is told of it again, and an answer that came before the restart is delivered.

Choose a lead's child settings once and the next worker its orchestrator starts uses them, even during a running turn. The runtime, model, reasoning level and permission mode follow the starter together. Changing any part on the orchestrator overrides all four there. Remove the override to follow the lead again. Changes apply in both directions, including a switch to Bypass. They never change an open session's own settings or lift a grant or linked machine's limit. If a child on this machine is still opening when you tighten its inherited mode, the daemon refuses the start rather than let it run above that limit. Start it again to use the new choice.

Closing a starter or restarting the daemon keeps the link. Deleting a starter leaves its children with its last choice. Forks and choices saved by earlier versions count as independent choices. An agent can still have its own requirements: `orchestrator`, for example, can run on the starter's own model while its workers use the chosen one. See [What started sessions run with](/protocol#what-started-sessions-run-with).

A [linked machine](/mesh#driving-another-machines-sessions) uses its own defaults, but the child opens in at most the mode chosen for child sessions when the starter sends the request. Later changes on the starter don't reach that child, even if it's still opening.

The `sessions` tool doesn't refuse a session for the budget: a session started past it waits `queued` like a subagent run, and the tool's `list` and `wait` show its place in line. A turn that waits for a person, or for sessions or subagents it started, gives its slot back while it waits, so those can run, and its tools work on without one. A subagent waiting for an answer to its question gives its slot back too, so the session that answers it can run. Before its next model request or compaction either takes a slot again, in line: meanwhile its job shows `queued` again with its place in line. Small side calls, such as a turn's title, aren't counted.

A Claude Code, Antigravity, or Kiro session's agent makes its own model requests, which Rho can't hold back. So its turn gives its slot back only while both hold:

- the turn waits for sessions or subagents it started, or for a person to answer an approval or question that one of Rho's tools asks;
- the agent waits in a call of a tool Rho serves it, such as `sessions` `wait`, or, on Antigravity and Kiro, in an `await` of a call still running, with no tool call of its own in progress.

The agent makes no request until it has the answer, while a call of its own, such as a Claude Code `Task` subagent, may. So an approval the agent asks for a tool call of its own keeps the slot: that call counts as in progress. The turn takes a slot again, in line, the job `queued` meanwhile, before each answer goes back to the agent, an Antigravity or Kiro call's answer that it is still running included, since the agent goes on while that call runs. It keeps that slot until it gives it back again.

So no more than `agent_concurrency` started sessions and subagents make those requests at once, except that a Claude Code, Antigravity, or Kiro agent's requests can run without a slot:

- after an Antigravity or Kiro answer that had to go back before the slot came free, to stay within agy's 3-minute limit on an MCP call, which Rho keeps to for Kiro too. The daemon logs a warning naming `behavior.agent_concurrency` and its limit, and the turn's transcript says so, once until the turn has a slot again. Until then the turn's later answers wait in no line: each takes a slot only if one is free at once, which ends the overrun, and goes back without waiting otherwise;
- while a tool call of the agent's own that it started after the turn gave its slot back runs;
- while a call the agent reported completed goes on working: a Claude Code Bash or `Task` call run in the background may report completed while its work, model requests included, goes on;
- should the budget ever end a wait without a slot, which the daemon logs as an error.

In each case, the turn takes a slot again before the next answer goes back.

The tool also caps how many sessions each session may have running or queued at once, at 512 (the highest number `agent_concurrency` takes; no cap while it is `"unlimited"`), since each is opened before its turn queues, and how deep they may nest, as the [MCP server's limits](/mcp-server#limits) do: [`behavior.max_session_depth`](/configuration#behavior), 10 by default. A session keeps the depth it opened at for every turn: a prompt from another session, even one it started, never runs it deeper, and only narrows what the turn may reach.

Two sessions that did not start each other, such as two leads you opened, can talk: each prompts the other, and each turn's end wakes the session that prompted it. Nothing else would stop them, so the tool counts their conversation. A `prompt` sent from a turn that the prompted session's own prompt started or joined, or that took its notice, is a reply, one hop of their conversation, whether it starts a turn or joins one. Past [`behavior.max_peer_conversation_hops`](/configuration#behavior), 20 by default, it is refused and not sent: `could not prompt <session>: peer conversation budget: limit 20, asked 21; sessions <a> and <b> have replied to each other 20 times; the count starts over once a person writes to either, or the session that started one of them writes to that one ...`, naming the key. So a message of yours to either session starts the count over, and so does one from the session that started it, a `prompt` or an `answer`: two workers of one lead can go on for as long as the lead directs them. A session further up, or a notice rho writes, such as a turn's end, starts nothing over. One gap follows: a starter that keeps writing to one of them automatically, as on a schedule, keeps starting the count over. A session and one it started never count, since a report ends a worker's work and its starter decides whether to go on. The count is kept on each session's job, so a restart doesn't start it over. Conversations are counted pair by pair: a ring of three or more sessions, each prompting the next from a turn the one before started, isn't counted yet. For two sessions on two machines, each machine counts the messages its own sessions send.

### Workflow runs

A workflow run started from a session runs in the daemon and shows in the list of sessions, under the session that started it. It follows its permission mode and never stops to ask you for approval. A node's `timeout_seconds` includes time spent waiting for an agent slot.

If the daemon stops during a run, the run shows as `interrupted`. The daemon doesn't resume it on its own. Resume it with the session's `workflow` tool, or with `rho workflow resume --recover-uncertain` once you have checked that no process the interrupted node started is still running.

### Pull requests {#pull-requests}

A session's agent can watch pull requests with the [pull request tools](/tools-workspace#pull-requests), on GitHub and on any forge you set up in [`[forges]`](/configuration#source-control-forges), and the daemon starts a turn in the session when one changes. Only a session whose client takes daemon turns (`idle_wake: turn`), as Rho's terminal UI does, has the tools, since nothing could wake any other, and so does a session another session started as an agent with `starter_hears: reports` ([above](#sessions-other-sessions-start)): a `rho run --detach`, ACP, or `idle_wake: never` session has none, and neither has one a T3 Code thread opened (`child_threads: host`), which has T3's own. A [Claude Code session](#external-agent-sessions) has the tools that link pull requests and list them without that; only `watch_pull_request` and `unwatch_pull_request` need `idle_wake: turn`, or a session that reports to its starter. One that runs an [agent of Rho's](/subagents/claude-cli#leads-and-workers) doesn't if the agent's `tools:` leave out `pull_requests`.

The daemon reads the watched pull requests with `gh` on its own machine every 60 seconds: a short summary of each, batched per host, then a full read of each one that changed or went 10 minutes without one. On a host with a [forge adapter](/integrations/forge-adapters) it reads through that instead.

For git.cafe the daemon runs `cafe`; for gitea.com and codeberg.org it runs `tea`. [Sign in with the CLI](/configuration#source-control-forges) on the daemon machine. An explicit forge entry overrides the built-in provider.

For gitlab.com, the daemon looks for `glab` on the login `PATH`. Sign in there with `glab auth login --hostname gitlab.com`. An explicit [forge entry](/configuration#source-control-forges) takes precedence.

The daemon looks for `gh` on its own `PATH`, then through your login shell (`SHELL`, else the one your account names), then among [mise](https://mise.jdx.dev)'s shims (`MISE_SHIMS_DIR`, else `shims` in mise's data folder: `MISE_DATA_DIR`, else `mise` in `XDG_DATA_HOME`, `~/.local/share/mise` by default, or `%LOCALAPPDATA%\mise` on Windows). That way a daemon started from a desktop app or a non-interactive ssh session still finds a `gh` that only your interactive shell's rc file puts on `PATH`. A `shims_dir` set in mise's config file is not read, and a shim runs only when mise has a `gh` version to run, as from its global config. Rho UI looks for its own `gh` the same way. To run another `gh`, or to read pull requests on GitHub Enterprise, set [`[forges]`](/configuration#source-control-forges).

Clients such as the TUI's [`/pr`](/interactive-tui#pull-requests) and Rho UI also [list and show a session's pull requests](/protocol#session-pull-requests) over the daemon's socket: the session's linked pull requests, and the pull request of the branch its workspace has checked out, which the daemon looks up only for a repository whose `origin` is on a built-in host or a host in [`[forges]`](/configuration#source-control-forges). A session a client lists is read every 5 minutes, a pull request on a client's screen every 30 seconds, and each stops two periods after the client last asked. A pull request that is linked but not watched, and that no client asks about, is read every 5 minutes until it merges or closes. The branch is looked up only while a client asks; the open pull request it finds is then linked, and read as other links are.

Every read through `gh`, whoever it is for, spends the signed-in account's GitHub API points from one budget per host. When an account has 50 points or fewer left, the daemon stops all reads of that host until GitHub resets the budget, logs one warning, and `watch_pull_request` refuses with the points left and the reset time. Clients see the pause beside each pull request on that host.

When the last of a session's linked pull requests merges, whether its agent watched it or not, the daemon marks the session done, so clients that sort sessions by their [marks](/protocol#session-marks), such as Rho UI, show it as finished; for a watched one, once the turn that tells the agent of the merge is over. A session that works in a [worktree of its own](#sessions-in-worktrees), as the workers a lead session starts do, counts its branch's pull request too: when a lookup, while a client lists or shows the session, finds it open, or finds it merged when it opened after the daemon added the worktree, the daemon links it to the session with the origin `branch`, so its merge marks the session even after its worktree is gone, and also when it opened and merged while no client listed the session. In a folder of several worktrees of its own, each repository's branch counts, and the session is done once all their pull requests merged. A session in a checkout it may share, such as a clone you switch branches in, gets no such link. Nor does a session started in a folder that is not a repository but holds several, such as clones side by side or under `src/`: the daemon looks up the pull request of each one on a branch other than its default, or whose [forge adapter goes by commit](/integrations/forge-adapters#by-commit), at most 100, the most recently used, and shows them beside the session, but links none, since other sessions may work in the same folder. A session you pinned stays pinned, and one you snoozed stays snoozed until its snooze ends. Sending the session another prompt makes it active again; a prompt another session's agent sends through [session control](/sessions#starting-and-driving-other-sessions), such as a lead telling its worker that its pull request merged, does not: when the session was finished as that prompt's turn began, or was marked done while it ran, the daemon marks it done again just after the turn's end is reported, as long as its linked pull requests are all still merged then. Before it checks, it looks up the branch of the session's own worktree, or of each one in its own folder, so a pull request the turn opened there, as when the lead gives a finished worker new work, keeps the session active until that pull request merges. The next prompt doesn't wait for that lookup: yours leaves the session active, and after an agent's, the end of its turn looks again, unless a session, subagent, or workflow the session started is still in progress. A session with another linked pull request that has not merged, open or closed, is not marked, except that a `branch` link that closed without merging doesn't count: the branch's next pull request, or the same one reopened, takes its place. When a branch's pull request merges and the branch gets a new one, that one is linked too, and its merge marks the session again. Neither is one whose pull request had merged before the daemon first read it for the session, as one linked for reference, or a branch's pull request the daemon first found closed, or already merged but opened before the worktree, or one whose head is the repository's default branch. Nor is a session while a session, subagent, or workflow it started is still queued, running, or waiting for input, as a lead session's worker that has opened no pull request yet; the daemon does not mark it when that work ends, so it stays listed until you mark it or a later merge does.

A session that [reports to its starter](#sessions-other-sessions-start), such as an `orchestrator`, which merges its workers' pull requests and may link none of its own, is also marked done when it reports `done`, once that turn's end is reported, as long as none of its linked pull requests is left unmerged; the sessions it started may still be working, as a worker woken to hear its pull request merged. A later turn that tells its starter anything else, another kind of report, a failure or an answer the provider's content filter stopped, clears the mark, so it shows as active again. One that tells nothing keeps it done, unless you prompted it: a turn the daemon starts for its background work, a lead's prompt that gets no report, a prompt cancelled before its turn began, or a turn a daemon restart cut short. The mark is saved with the session, so it stays across a daemon restart.

The daemon keeps each session's links, watches, and undelivered news in `<rho home>/daemon/pull-requests/` (`~/.rho/daemon/pull-requests/` by default), one file per session, so they survive a restart. [Deleting a session](/sessions#listing-renaming-exporting-and-deleting-sessions) deletes its file. News for a session the daemon unloaded reopens it for a turn, once per batch of news: if that turn fails before it takes the news, the news waits for the session's next turn. That works after a daemon restart too, and with no client connected. After the daemon starts, news waits for as long as the [idle period](#unloading-idle-sessions), 60 seconds by default, so that a client coming back opens the session first.

A session the daemon opens by itself never gets more rights than it had. It runs in the permission mode it was last in, or a stricter one, even if your config is now more permissive, and with the project trust and session limits it had. Its project's hooks also need [`trust_project_hooks`](/hooks/protocol#trust): turned off since, the session opens without them, and if you have never set it, a session that trusted them opens only if its project has no hooks, and then without that trust. A project whose hooks file can't be read, or has a wrong hook that may block tools, counts as having some. A session that keeps its own model never moves to another: if that model can't sign in from your login shell, the daemon doesn't open the session. It still asks you for what that mode asks, and waits for your answer. The daemon saves these with the session's job, never the client's environment, credentials or MCP servers. So after a daemon restart the session runs with your login shell's environment, and without MCP servers its client brought until a client opens it again after it unloads; a client that attaches meanwhile joins it as it is. Your config's own MCP servers load as always.

If the daemon can't open the session, the session shows a failed turn that says why, its starter is told if it reports to one, and the news waits for its next turn. A session last opened by an earlier rho shows no failure: it has nothing saved to open it with, so after a daemon restart its news waits, as before, until you open it once. Its starter is told that it waits ([started sessions](#sessions-other-sessions-start)).

### Messages sent during a turn {#queued-messages}

A client can leave a message for a session that is busy ([protocol](/protocol#a-session-s-queue)). The daemon keeps it and runs it as a turn of its own once the turn before it completed, whether or not a client is connected.

If that turn ends any other way, such as when you cancel it or it fails, the messages wait. Your next message runs first, and the waiting ones follow. The same goes after `rho daemon stop` or a crash. After `rho daemon restart` or an update they run by themselves; a turn the restart interrupted continues first, once a client opens the session ([Updates](#upgrading-in-place)).

The daemon never saves a client's environment. So after it stopped or restarted, a waiting message runs without the variables of the client that sent it: in the environment of the client that opens the session first, or, when the daemon runs the message by itself, in your login shell's.

The daemon keeps waiting messages in `<rho home>/daemon/queues/`, one file per session. A file it can't read, such as one a newer Rho saved before you went back to an older one, is kept there as `<session id>.unreadable` (a second one as `<session id>.unreadable-2`, and so on), and the session tells you its path when you next open it; those messages don't run. Deleting a session deletes its files. A session deleted without the daemon, or whose files were moved away, loses them at the daemon's next check, as it does its [pull requests](#pull-requests).

### Unloading idle sessions

After a session sits idle for 60 seconds, the daemon unloads it. It stops the session's MCP servers and releases the session file, so another program, such as a foreground `rho run`, can open it. The next prompt or attach reopens it within moments. A reopened session has a new event stream, so a client's cursor from before no longer resumes it; a client that sends the last saved entry its stream marked resumes from there instead of replaying the whole conversation ([resuming from a saved entry](/protocol#resuming-from-a-saved-entry)). Its input requests' ids go on from where they left off, after a daemon restart too, so an answer a client sends to a request from before, such as from a push notification, is refused as no longer open rather than taken by a newer request ([answering a turn's requests](/protocol#answering-a-turn-s-requests)).

A session is not idle while a turn, subagent, workflow run, or background process of its own is running, while a [queued message](#queued-messages) is about to run, or while a client follows it. That includes the work a Claude Code session started through the tools Rho serves it; results of that work no turn has delivered yet count only when the daemon will wake the session to deliver them (`idle_wake: turn`), and stop counting once it gives up waking for them, as for a Rho session. A lead, or another session that is [compacted once it is quiet](/configuration/compaction#quiet-sessions), stays loaded until that is done.

A session that never saved anything is discarded instead of unloaded, and can't be reopened. If the daemon made a folder for that session, it removes the folder too, if it is empty and nothing else uses it. When the daemon stops or restarts, it does the same for each unsaved session no client is following; a folder whose session a client still follows stays, since the client may open a new session there.

Only a folder that [`rho/fs/make_folder`](/protocol#files-on-the-daemon-s-machine) made directly in `<rho home>/leads` or `<rho home>/scratch` can go this way, so make a folder you want to keep somewhere else. The daemon never removes:

- a folder it didn't make, or one that took the place of a folder it made
- a folder that holds anything, hidden files included
- a folder another job or a running process of yours, such as a terminal, works in, one another session added, or one that has a saved session. A [session another agent runs](#external-agent-sessions), such as Claude Code, counts as saved from the start
- `leads` and `scratch` themselves, or anything made through one that is a symlink
- a folder it made before it last started, since it keeps no record of them on disk

A reopened session reads the current `config.toml`. It keeps the model, reasoning level, fast mode, and permission mode you chose for it. Approvals you granted for the session reset.

To change the idle period, run the daemon yourself with `rho daemon run --unload-idle-after 10m`.

### Guest links

A compatible owner frontend can share **one loaded session on this daemon**. The frontend must check `DaemonFeature::GuestHost`, then `rho/host/guest/status` (`pack_error` means the next share is not ready). These calls require a frontend with `answer` on the local socket or Windows named pipe, an SSH-forwarded socket, or a full paired device on an updated bridge. They are not session-control, agent, MCP or linked-machine operations. There is no guest CLI.

Rho downloads the pack only when such a frontend asks it to, with [`rho/host/guest/install`](/protocol#installing-the-guest-page), where the daemon names `DaemonFeature::GuestPackInstall`. Rho UI, from 0.27.0, also downloads it itself when a person opens **Share session** and the pack is missing or unusable, except over a bridge. A release build of Rho UI also replaces a pack that is older than itself or has no release noted in `guest/rho-ui-guest-v1.release`.

**To install or upgrade it by hand**, run one line on the machine running the session, not the one controlling it, as the user who runs Rho there. If Rho uses another home than `~/.rho`, first set it in the same terminal: `export RHO_HOME=/path`, or `$env:RHO_HOME = "C:\path"` in PowerShell.

On Linux or macOS:

```sh
curl -fsSL https://matthewyjiang.github.io/rho-ui/install-guest.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://matthewyjiang.github.io/rho-ui/install-guest.ps1 | iex
```

This installs the newest Rho UI release's pack, checks it against the release's checksum and notes the release. A running link keeps the pack it started with until it ends. For an older release, or a machine without internet, see [Rho UI's guide to guest links](https://matthewyjiang.github.io/rho-ui/guide/guest-links).

Use a **dedicated HTTPS origin** on a trusted reverse proxy forwarding to `127.0.0.1:8788` on that host. Preserve `Origin`, paths, bodies and gzip; disable request/response body logging, caching, redirects and automatic POST retries. Never forward the daemon socket, bridge or owner web app. End desktop shares and stop any previous forward first. A port conflict refuses creation. For local testing only, use `http://127.0.0.1:8788`. Keep the daemon and proxy running after logout (see [machines](guide/machines.md)).

`rho/host/guest/create` takes `session`, `origin` and `access` (choose `view` by default). **Only choose `prompt` for someone you trust to run commands as you and reach linked machines, even while you're away.** The guest cannot answer approvals. Anyone with the full URL can read the shared text, which itself may contain secrets. Only ordinary text and assistant replies are shared, not tools, reasoning, attachments or metadata. Only native Rho sessions are supported. The guest history starts when the daemon loads the session. Earlier saved rows, command replies and unverified inputs are omitted; replacing the conversation ends the link. Sessions started by another job or machine can only be viewed. Copy the returned `/guest#…` URL once; don't log it. If delivery is uncertain, check status rather than retrying.

Closing the UI or SSH connection does not revoke the link. Reconnect as an owner, read `active` from status and send its `id` to `rho/host/guest/revoke`. Revoke before reissuing. Links end on revocation, after one hour, on session unload/replacement, on granting device credential invalidation or when the daemon stops or restarts. This prevents new guest turns; it does not cancel a turn already accepted.

### Session attachments

A full frontend can send files to a loaded, save-enabled session that permits
attachments. This includes a new session before its first save. Resolve and
attach to the final session first, including after changing worktrees or
forking. Sending uses the existing daemon connection, either directly, over
SSH forwarding, or through a paired WebSocket bridge. The bridge needs no SSH.
Agents, observers and linked machines cannot upload. Uploading grants no
extra tool permissions and does not copy files to a separate runtime.
The workspace and the session's upload directory must not contain one another.
For example, with the default store, open a project folder rather than the
entire home directory.

The daemon stores a verified batch together under `RHO_HOME/uploads`, not
in the project. Only the generated links need to go in the prompt or steer.
The model can request a separate tool read under the usual policy. Cancel
before publication or disconnect to abandon unfinished work. Cleanup is
asynchronous. A finished batch stays even after a lost reply, failed send,
rewind or saved session unload. Sending again can make another copy. Delete
the owning session to remove its files. Forks reference the original files.

Discarding an unsaved session also removes its files. On startup the daemon
removes abandoned partial batches and completes recorded retirements. If it
crashes after publication but before the first save or recorded discard, a
complete batch can remain and count against storage. An absent session in
the catalog alone is not evidence that the files are safe to delete.

The daemon grants 256 KiB per chunk, up to 4,096 files per batch, one open
batch per connection and four batches and four data operations daemon-wide.
It reserves at most 512 MiB per session and 1 GiB in total, leaving at least
512 MiB free at admission after outstanding reservations. Charges round up
to allocation units (at least 4 KiB) and include a unit per file and directory,
even for empty files. A 512 MiB file therefore does not fit. Storage can still
run out during a write. On a limit error, compare the requested and available
amounts: let other transfers finish, reduce the batch or free storage before
trying again. See the [wire contract](protocol.md#session-attachments).

## Environment

Commands a session runs use the environment of the terminal or editor you prompted from, not the daemon's. `PATH`, mise shims, `SSH_AUTH_SOCK`, and an active virtualenv work as they do in your shell. Each prompt sends the current environment, so after `mise use` or `export FOO=bar`, the next prompt's commands see the change.

- A background process keeps the environment it started with.
- If a prompt brings a different environment, Rho asks again about commands you allowed for the session.
- Rho removes provider API keys, such as `OPENAI_API_KEY`, from the environment of commands, as in Rho 2.
- For commands it launches, Rho sets `RHO_HOME` to that daemon's home and, on Unix, `RHO_DAEMON_RUNTIME_DIR` to its runtime directory (empty when it uses the home). Rho restores both variables after its Bash startup files run, so a direct `rho` command reaches the serving daemon. The command itself or a further shell it starts can change them again. Other programs keep the client's `XDG_RUNTIME_DIR`. The daemon home and runtime directory must be UTF-8 for a session to open.
- Rho sets `RHO_SESSION_ID` to the session's id for the commands, MCP servers and Claude Code, Antigravity, Devin and Kiro agents it runs for a session, in place of any your terminal has. With it, `rho triggers` knows [whose trigger](/tools-workspace/triggers#what-an-agent-may-do) it adds. It tells a program whose command it is, and isn't a protection: a command can change its own environment. A hook gets it only if its `env` lists it, and a trigger's check only if an agent added the trigger. Rho sets none for the commands you run yourself, with `!` or in a terminal, but a program that a session started, such as a tmux server or a `rho run`, passes its own on to what runs inside it.
- Each session's commands get a temp directory of their own as `TMPDIR` (`TMP` and `TEMP` on Windows), so sessions never overwrite each other's scratch files. It is `rho-<uid>/<16 hex digits from the session id>` in the daemon's temp directory (`/tmp` on macOS; `rho\...` on Windows), stays the same across turns, and is left for the OS to clear, except the files its [browser downloaded](/tools-workspace/browser#downloads), which are deleted with the session. Hooks, MCP servers, and Claude Code, Antigravity, Devin, and Kiro subagents keep your own temp directory.
- MCP servers and OpenAPI sources use the environment from when the session opened. Hooks use the environment of the prompt that runs them.
- [Claude Code](/subagents/claude-cli), [Antigravity](/subagents/antigravity), Devin, and Kiro subagents get the full environment, API keys included, since they sign in on their own.
- A workflow run keeps the environment it started with. If a later resume finds a different interpreter for a script on its `PATH`, the run fails with `frozen filesystem identity drift`.

Project trust variables (`RHO_TRUST_PROJECT_HOOKS`, `RHO_TRUST_PROJECT_AGENTS`, `RHO_TRUST_PROJECT_PLUGINS`, and `RHO_TRUST_PROJECT_OPENAPI`) come from the terminal that opens the session. A prompt from a terminal with different trust settings is refused, and the error names the variables that differ. Open a new session from that terminal, or set the same variables. One exception: if the daemon opened the session again by itself without the hooks trust it had, a prompt with `RHO_TRUST_PROJECT_HOOKS=1` is accepted, and the session goes on without its project's hooks until it unloads and a client opens it again.

A terminal that doesn't set `RHO_TRUST_PROJECT_HOOKS` leaves hooks to the [`trust_project_hooks`](/hooks/protocol#trust) setting, and can prompt a session whether or not it trusts them.

### The daemon's own environment {#starting-automatically}

When a client starts the daemon, the daemon keeps only a few variables from that client's environment:

| Kind | Variables |
| --- | --- |
| Paths and user | `HOME`, `USER`, `LOGNAME`, `PATH`, `TMPDIR`, `XDG_RUNTIME_DIR`, `RHO_DAEMON_RUNTIME_DIR`, `XDG_CACHE_HOME`, `XDG_CONFIG_HOME`, `GIT_CONFIG_GLOBAL`, `LD_LIBRARY_PATH`, `DYLD_LIBRARY_PATH`, `RHO_HOME` |
| Locale | `LANG`, `LC_ALL`, `LC_CTYPE`, `TZ` |
| Network | `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY` and their lowercase forms, `SSL_CERT_FILE`, `SSL_CERT_DIR`, `RHO_SSRF_ALLOW_RANGES` |
| Daemon settings | `RHO_LOG`, `RHO_CLAUDE_AGENT_CONCURRENCY`, `RHO_MODELS_PATH`, `RHO_PROTOCOL_COMPRESSION`, `RUST_BACKTRACE` |

The daemon reads these once, when it starts. After you change a proxy setting or `RHO_LOG`, run `rho daemon stop`. The next `rho` command starts a daemon with your shell's values. On Linux, `rho doctor` warns when they differ.

`RHO_SSRF_ALLOW_RANGES` applies to every session's web tools. If you run `rho daemon run` yourself, or from a service manager, the daemon keeps its whole environment.

## Credentials

A session signs in with the API keys in the environment of the client that opens it, such as `OPENAI_API_KEY` or `GITHUB_TOKEN`. A key there wins over a saved one. Without one, the session uses your [credential store](/authentication-and-models#where-credentials-live) and asks you to sign in if it finds nothing.

- A session keeps the keys it opened with while it stays loaded. A prompt from a terminal with a different key still runs on the first one.
- An API key in the daemon's own environment signs in no session. Put it in your shell, or save it with `rho login`.
- `rho login`, `/login`, and the editor's sign-in run through the daemon. Running sessions pick up the change at their next prompt.
- The daemon fetches a provider's model list once you sign in to it, and every signed-in provider's on `/refresh-models`. Antigravity's models are the ones its last new session offered; `/refresh-models` also opens an empty agy session to read them. Clients share the lists it fetched, and each offers the models its own credentials reach.
- You can't replace or remove a key with `rho login` or `/logout` while your shell sets it. Unset it first.
- `RHO_CREDENTIAL_STORE` in your shell picks the store for the sessions you open.
- For the [Ollama Cloud device key](/providers/ollama-cloud#setup-with-a-device-key), set `OLLAMA_DEVICE_KEY_DIR` to an absolute path. Without it, Rho uses `~/.ollama`.

On Linux, the daemon reaches the system keyring through your desktop session. A daemon started from SSH, or on a machine without a desktop, can't reach it. Rho then refuses to save credentials to the keyring rather than fall back to a file. `rho login` offers the file store instead. You can also switch with:

```bash
rho credential-store set file
```

`rho daemon status` and `rho doctor` show which store the daemon uses and why it can't reach it.

On macOS, only processes in your login at the Mac's screen can use the login keychain, which `gh`, 1Password's SSH agent, and other tools read. A client in an SSH login, as Rho UI's remote setup is, starts the daemon in that screen login through a launchd agent while you are logged in there, so the commands its sessions run can use the keychain. The daemon then stops when you log out at the screen; the next client starts it again. With nobody logged in at the screen, the daemon starts in the SSH login and can't use the keychain. `rho doctor` warns when the daemon runs outside your screen login, and `rho daemon restart` moves it there.

## Configuration changes

You don't need to restart the daemon after you edit `config.toml`. Each new session reads the file as it is when it opens, including one you start with `/new`. A session that is already open keeps most settings until it reopens.

Some settings reach open sessions sooner:

- `agent_concurrency` and [`suggest_next_message`](/configuration#suggested-next-message) apply at once. A model chosen for `prompt-suggestion` applies from the next suggestion.
- Advisor, compaction, codemode, and session-title settings apply at each session's next turn.
- Custom providers and `[providers.ollama]` apply at the next turn. A session whose provider you removed fails each turn until you add it back or switch models.

If `config.toml` stops loading, open sessions keep the last good settings. A new session fails with an error that names each problem:

```text
could not open session: invalid config file /home/you/.rho/config.toml:
`behavior.edit_tool`: must be one of auto, str_replace, apply_patch (line 12, column 13)
```

Fix the file and open the session again.

The daemon reads these from its own environment only when it starts: `RHO_LOG`, `RHO_HOME`, `XDG_RUNTIME_DIR`, `RHO_CLAUDE_AGENT_CONCURRENCY`, `RHO_CREDENTIAL_STORE`, and `--unload-idle-after`. Run `rho daemon stop` to apply a change. `RHO_CREDENTIAL_STORE` in your shell still picks the store for the sessions you open ([Credentials](#credentials)).

## Updates {#upgrading-in-place}

When you update Rho, the running daemon notices the new executable and switches to it once nothing is running. It doesn't interrupt your work. While it waits, `rho daemon status` shows `upgrade  pending to <version> (<N> in progress)`. Running turns, sessions being opened, subagents, workflow runs, background processes, active session uploads, [messages about to run](#queued-messages), logins, and installs of a [runtime](/protocol#installing-a-runtime) or the [guest page](/protocol#installing-the-guest-page) in progress, and questions waiting for an answer all keep it waiting.

`rho daemon restart` switches right away and interrupts running turns. Each TUI turn continues once the TUI reattaches to its session, which it does by itself: the daemon shows a notice and starts a turn that tells the model the restart cut its last turn short. That message is saved as the turn's user message, marked as rho's ([who wrote a user message](/protocol#who-wrote-a-user-message)), so a reopened Rho session can show it as rho's notice rather than as yours; a reopened [Claude Code session](#external-agent-sessions) shows the notice instead. A Claude Code turn the restart cut short before Claude got your prompt continues with that prompt rather than the note. The daemon waits for that attach because a session's environment and credentials come only from its client; if [pull request news](#pull-requests) opens the session first, the turn continues then, in your login shell's environment. A prompt the restart cut off before the daemon saved it, while the TUI still waited for its answer, doesn't continue either: the daemon refuses it as stopping, and the TUI sends it again to the restarted daemon. Only sessions whose client takes turns the daemon starts, as the TUI does, continue, and only turns without a time limit: a `rho run --detach` session stays `interrupted`. So does a session no TUI reattaches to and no news opens, and every turn that a stop, a crash, or a cancel ends. If the sessions take more than 10 seconds to save and close, the daemon exits instead of restarting in place. `rho daemon restart` then starts a new one and says so, and the next daemon continues the turns all the same. A session an agent opened with `sessions new` doesn't continue either, since no client attaches to it to continue its turn, even one started as an agent with `starter_hears: reports`, which takes the daemon's turns otherwise. Nor does a turn in a session you had closed, which an agent's prompt reopened, unless a client followed the session when the turn started. Instead, the session whose `sessions` call started the interrupted turn is told it was `interrupted`, as it is told of any started turn's end, once a client that takes the daemon's turns opens that session again, as the TUI or Rho UI do when they show it. That holds after a stop or a crash too. Its agent can then prompt the session again.

If you install with mise or Homebrew, the new version lands at a different path, and the daemon can't see it. Run `rho daemon restart` from the new version once your work is done.

When the daemon stops, restarts, switches to a new version, or makes way for another daemon, as `rho update` and `rho daemon restart` sometimes have it do, it tells every connected client which, and the new version, before it disconnects them, also clients that follow no session ([protocol](/protocol#when-the-daemon-stops-or-restarts)). So a client can reconnect by itself after a restart or an update, and leave a daemon you stopped stopped.

A [`rho mcp serve --http`](/mcp-server#http-updates) or [`rho daemon serve --http`](#over-http) service switches to the new version by itself too: `rho mcp serve --http` once calls under way finish, and `rho daemon serve --http` once each open WebSocket has received the daemon's answers to the requests it already sent and closed with `1001` (`Away`), so clients reconnect to the replacement on the same address, on Windows after a moment in which nothing listens, while the daemon's turns keep running.

## Versions

If your `rho` and the daemon are different versions, here is what happens:

| Situation | What happens |
| --- | --- |
| Compatible versions | `rho` connects. |
| Same protocol, different build | `rho` connects, and the TUI shows a notice. Run `rho daemon restart` to replace the daemon. |
| Older daemon with no work and no other clients | `rho` replaces it. |
| Older daemon in use | `rho` fails and tells you to run `rho daemon restart`, with how many jobs and clients it would interrupt. Run it, or wait until the daemon is free. |
| Newer daemon | `rho` fails and tells you to update. A TUI left open across an update hits this. Reopen the session with `rho --resume <id>`. |

`rho daemon stop` and `rho daemon restart` work with any daemon version.

A program that starts the daemon, such as a desktop client over SSH, can run `rho daemon start --json`. It prints one JSON object: `{"outcome": "running", "pid", "version"}` once a daemon answers, or, when the daemon's protocol and this `rho`'s are incompatible and the daemon was left running, `{"outcome": "refused", "mismatch"}` and exits with status 1. `mismatch` is the refusal's data from the [protocol's handshake](/protocol#connection), as this `rho` reads it: which side to change and, for an older daemon, what restarting it would cost. Any other failure prints no JSON, only the error.

## Checking the daemon

`rho doctor` and `/doctor` report on the daemon without starting one. `rho doctor --json` includes the same checks.

| Row | Warns or fails when |
| --- | --- |
| `Daemon` | The daemon's version is different from yours, or can't work with it ([Versions](#versions)). |
| `Daemon socket` | The socket or its directory is open to other users. |
| `Service` | A systemd unit of Rho's (`rho-daemon-http.service`), or one you saved for an MCP server (`rho-mcp.service`), is there but not enabled ([Running as a service](#running-as-a-service)). |
| `Daemon environment` | The daemon's proxy settings or `RHO_LOG` differ from your shell's (Linux), or the daemon runs outside your login at the screen, where it can't use the login keychain (macOS). |
| `Daemon credential store` | The daemon can't reach its credential store ([Credentials](#credentials)). |

## Socket and permissions

Only your user can connect to the daemon. It listens on no network port.

On Linux and macOS, the daemon listens on a Unix socket, `daemon.sock`, under `$XDG_RUNTIME_DIR/rho/` or, without `XDG_RUNTIME_DIR`, under `~/.rho/run/`. Rho refuses to use the socket directory if other users can access it. Socket paths are limited to 107 bytes on Linux and 103 on macOS. If yours is longer, Rho fails with an error. Point `RHO_HOME` or `XDG_RUNTIME_DIR` at a shorter directory.

On Windows, the daemon listens on a named pipe that only your user can open. `Ctrl+C` stops a `rho daemon run` started in a console.

## Over HTTP {#over-http}

To reach the daemon from a host that cannot use SSH, run the HTTP WebSocket bridge beside it. For Rho UI, [`rho daemon bridge setup`](/bridge) does all of this in one command: the daemon then serves the bridge itself, and a service keeps it running. By hand:

```bash
rho daemon token rotate laptop
rho daemon serve --http 127.0.0.1:8766
```

`rho daemon token rotate <name>` prints a `rho_daemon_` bearer secret once on stdout and keeps only its SHA-256 hash in your credential store (separate from `rho mcp token`). Manage tokens with `rho daemon token list [--json]` and `rho daemon token revoke <name>`; rotations and revocations apply without restarting the bridge: the next connection with the old secret is refused, and the bridge closes that token's open WebSockets with `1008` (`Policy`) within 7 seconds: it stops taking their requests within 5, then delivers what the daemon already has for them. While the credential store cannot be read, the bridge refuses new connections and closes open WebSockets with `1011` (`Internal Error`), logging why for each one: an open connection does not outlive the store that authenticated it.

- **Access level**: a daemon HTTP token grants full user-level `rho-protocol` access (opening sessions in any workspace, answering approvals, editing config, and stopping or restarting the daemon). Treat it like SSH login for that user.
- **Binding and tunnels**: `--http` accepts only loopback (`127.0.0.1`, `::1`) or a private/overlay network address (`10.x`, `172.16–31.x`, `192.168.x`, `100.64.0.0/10` such as Tailscale or NetBird, or IPv6 ULA). On a non-loopback address traffic travels as plain HTTP/WS, so use an encrypted overlay network or put TLS in front of a loopback bind (`--allow-host <hostname>` for the public `Host` header, matching any port unless it names one, as in `--allow-host rho.example.com:443`). Browsers cannot set `Authorization` on a WebSocket, so a browser client (`--allow-origin <origin>`) needs a proxy in front of the bridge that adds the header. A `--allow-host` or `--allow-origin` value that could never match a request stops the bridge at startup.
- **Lifecycle and updates**: the bridge starts the local daemon on demand and relays each authenticated WebSocket connection (`GET /ws`) to `daemon.sock` (or the Windows named pipe). Stopping or restarting `rho daemon serve` (SIGINT or SIGTERM, or Ctrl+C on Windows) closes each open WebSocket with `1001` (`Away`) once the daemon has answered the requests it already sent, and leaves the daemon and its running turns untouched; `rho daemon stop` stops only the daemon. Once `rho update` replaces the `rho` binary in place, `rho daemon serve --http` drains active WebSockets and moves onto the new binary. On macOS and Linux it re-executes on the same listening socket, so reconnecting clients wait in the backlog instead of being refused. On Windows it starts the new `rho.exe` with the same arguments, in the same console, and exits; the new one listens on the same address once the old one is gone, so a client that connects in that moment is refused and connects again. In a terminal, the shell then gets its prompt back while the server keeps running in that window until Ctrl+C there or the window closes. A service wrapper that watches the process, such as NSSM or WinSW, sees it exit and loses track of the new one, so restart such a service after updating instead. A `rho daemon serve --http` started on an address a bridge of the same rho home and credential store already serves says so and exits with success, so a service manager that starts one again records no failure. Keep it running across reboots with [Running as a service](#running-as-a-service). See [Protocol over HTTP](/protocol#over-http-websocket) for the WebSocket framing contract.
- **Scoop installs**: the bridge runs from a copy under `~/.rho/daemon/bridge-bin`, as the daemon runs from one under `~/.rho/daemon/bin`, so `scoop update` can replace Rho while both run. `rho daemon serve --http` starts that copy with the same arguments, in the same console, and exits. It does so when it starts, and again when an update replaces Scoop's `rho.exe`, which moves the bridge onto a copy of the new one. A service wrapper such as NSSM or WinSW loses track of it at once, so don't run a Scoop install's bridge under one; use [`rho daemon bridge setup`](/bridge) instead.

## Logs

The daemon writes its log to `~/.rho/logs/daemon.log`. If you run `rho daemon run` itself as a systemd service, it logs to the journal instead. Set `RHO_LOG` to change the level, for example `RHO_LOG=rho=debug`. The default is `info`. Whatever keeps a session in memory for an hour gets a line, `session kept loaded`, and another as it ends. `by` says what it is, such as `AwaitedWord` for a session that waits for one it started. If the daemon stops or the session is deleted first, there's no second line, and a restarted daemon counts the hour anew.

The log can contain provider error messages that echo credentials, so keep it private. Rho creates the file readable only by you. The journal doesn't get that protection.

## Running as a service

The daemon doesn't need a service. Rho starts it on demand. To have it running before anything connects, for example in a script, run `rho daemon start`.

### Keeping Rho running {#service}

Other machines and devices can only reach a daemon that runs. `rho daemon service on` installs a small service that runs `rho daemon start` when you log in or the machine boots, and every minute after. While the daemon runs, that does nothing, and turning the service on or off never interrupts it. [`rho daemon bridge setup`](/bridge) and pairing a device turn it on for you.

| System | The service |
| --- | --- |
| Linux | the systemd user unit `~/.config/systemd/user/rho-daemon-http.service` |
| macOS | the launchd agent `~/Library/LaunchAgents/dev.rho.daemon-http.plist` |
| Windows | the scheduled task `\rho\rho-daemon-http`, registered from `%USERPROFILE%\AppData\Local\rho\rho-daemon-http.xml`; it needs no administrator and opens no window |

- **After a crash, Rho is back within a minute.** The same goes for `rho daemon stop`: the service starts the daemon again, and stop says so. To keep it stopped, run `rho daemon service off` first.
- **It runs the `rho` you turned it on with.** If an update installs Rho at another path, as mise does, run `rho daemon service on` again from the new one, and then `rho daemon restart`. `rho update` reminds you.
- **It passes on `PATH`, `RHO_HOME` and `RHO_CREDENTIAL_STORE` only.** A proxy or certificate set in your shell, such as `HTTPS_PROXY`, doesn't reach a daemon the service starts. Set it for the whole login instead, for example in `~/.config/environment.d/` on Linux.
- **The daemon logs to `~/.rho/logs/daemon.log`**, whoever started it.

### Servers of their own

You need a service only for [`rho mcp serve --http`](/mcp-server#over-http) or [`rho daemon serve --http`](#over-http), which have to listen before any client shows up. For the bridge, [`rho daemon bridge setup`](/bridge) is simpler: it needs no server of its own. All examples below:

- Leave the daemon running when you stop or restart the service. Stop the daemon itself with `rho daemon stop`.
- Set `PATH`. A service doesn't get your shell's environment, and the sessions it starts for clients that send no environment look up tools, MCP servers, and CLI subagents on this `PATH`. Rho UI and the mobile app send the machine's login environment instead, whose `PATH` your login files build. Add the directories your tools live in, and any variable your sessions need, such as a provider key. On Linux, keep `/usr/bin` in it.
- Listen on `127.0.0.1`, or on this machine's private network address for a remote client or [hub](/mcp-server#remotes) to reach it. To reach the server from anywhere else, use a tunnel ([Over HTTP](#over-http)). An overlay network's address, such as NetBird's, can come up after `network.target`, and listening on it fails until then. The units below wait 10 seconds between tries (`RestartSec=10`); with systemd's default of 100 milliseconds, the unit reaches the start limit within a second and gives up. [Grok Bot](/integrations/grok-bot#hub-service) has complete units for a hub and its remotes, with `--name`.

### systemd

#### MCP HTTP server (`rho-mcp.service`)

Save this as `~/.config/systemd/user/rho-mcp.service`. Change `ExecStart` to where `rho` is installed and `PATH` to your own:

```ini
[Unit]
Description=rho MCP server
After=network.target

[Service]
ExecStart=%h/.local/bin/rho mcp serve --http 127.0.0.1:8765
# The sessions this server starts look up executables on this PATH.
Environment=PATH=%h/.local/bin:/usr/local/bin:/usr/bin:/bin
# Stop only the server. The daemon keeps running its turns.
KillMode=process
Restart=always
RestartSec=10

[Install]
WantedBy=default.target
```

Start it, and keep it running across logins:

```bash
systemctl --user daemon-reload
systemctl --user enable --now rho-mcp
loginctl enable-linger "$USER"   # optional: keep it running while you are logged out
```

Every request needs a bearer token. Create one for each host that connects, naming the workspaces it may reach. It prints the secret once ([Tokens](/mcp-server#tokens)):

```bash
rho mcp token rotate laptop --scope write --workspace ~/src/app
```

`systemctl --user restart rho-mcp` restarts the server and leaves the daemon's turns running. The server logs to the journal (`journalctl --user -u rho-mcp`). The daemon logs to `~/.rho/logs/daemon.log`.

#### Daemon HTTP WebSocket bridge (`rho-daemon-http.service`)

Save this as `~/.config/systemd/user/rho-daemon-http.service` to keep `rho-protocol` reachable over HTTP WebSockets (`GET /ws`) across reboots and auto-start the daemon on demand:

```ini
[Unit]
Description=rho daemon HTTP WebSocket bridge
After=network.target

[Service]
ExecStart=%h/.local/bin/rho daemon serve --http 127.0.0.1:8766
# Remote clients that omit environment inherit this PATH.
Environment=PATH=%h/.local/bin:/usr/local/bin:/usr/bin:/bin
# Stop only the bridge. The daemon keeps running its turns.
KillMode=process
Restart=always
RestartSec=10

[Install]
WantedBy=default.target
```

Enable it and issue a bearer token for each remote client:

```bash
systemctl --user daemon-reload
systemctl --user enable --now rho-daemon-http
loginctl enable-linger "$USER"   # optional: keep it running while you are logged out
rho daemon token rotate laptop
```

`systemctl --user restart rho-daemon-http` restarts the bridge and leaves the daemon's turns running. The bridge logs to the journal (`journalctl --user -u rho-daemon-http`).

### launchd

#### MCP HTTP server (`dev.rho.mcp`)

Save this as `~/Library/LaunchAgents/dev.rho.mcp.plist`. Change the `rho` path, `PATH`, and the log path to your own:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>dev.rho.mcp</string>
  <key>ProgramArguments</key>
  <array>
    <string>/opt/homebrew/bin/rho</string>
    <string>mcp</string>
    <string>serve</string>
    <string>--http</string>
    <string>127.0.0.1:8765</string>
  </array>
  <!-- The sessions this server starts look up executables on this PATH. -->
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin</string>
  </dict>
  <!-- Stop only the server. The daemon keeps running its turns. -->
  <key>AbandonProcessGroup</key>
  <true/>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>StandardErrorPath</key>
  <string>/Users/you/Library/Logs/rho-mcp.log</string>
</dict>
</plist>
```

Load it:

```bash
launchctl bootstrap "gui/$(id -u)" ~/Library/LaunchAgents/dev.rho.mcp.plist
launchctl kickstart -k "gui/$(id -u)/dev.rho.mcp"   # restart the server
```

Every request needs a bearer token. Create one for each host that connects, naming the workspaces it may reach. It prints the secret once ([Tokens](/mcp-server#tokens)):

```bash
rho mcp token rotate laptop --scope write --workspace ~/src/app
```

The server logs to the `StandardErrorPath` file. The daemon logs to `~/.rho/logs/daemon.log`.

#### Daemon HTTP WebSocket bridge (`dev.rho.daemon-http`)

Save this as `~/Library/LaunchAgents/dev.rho.daemon-http.plist`. Change the `rho` path, `PATH`, and the log path to your own:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>dev.rho.daemon-http</string>
  <key>ProgramArguments</key>
  <array>
    <string>/opt/homebrew/bin/rho</string>
    <string>daemon</string>
    <string>serve</string>
    <string>--http</string>
    <string>127.0.0.1:8766</string>
  </array>
  <!-- Remote clients that omit environment inherit this PATH. -->
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin</string>
  </dict>
  <!-- Stop only the bridge. The daemon keeps running its turns. -->
  <key>AbandonProcessGroup</key>
  <true/>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>StandardErrorPath</key>
  <string>/Users/you/Library/Logs/rho-daemon-http.log</string>
</dict>
</plist>
```

Load it and issue a bearer token for each remote client:

```bash
launchctl bootstrap "gui/$(id -u)" ~/Library/LaunchAgents/dev.rho.daemon-http.plist
launchctl kickstart -k "gui/$(id -u)/dev.rho.daemon-http"   # restart the bridge
rho daemon token rotate laptop
```

The bridge logs to the `StandardErrorPath` file. The daemon logs to `~/.rho/logs/daemon.log`.
