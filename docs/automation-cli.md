---
title: Automation and CLI
---

Use `rho run` for non-interactive automation. It sends one prompt and exits. By default, it prints the final answer to stdout. Add `--output jsonl` for a versioned event stream.

```bash
rho run "summarize this repository"
printf 'summarize this repository' | rho run --stdin
rho run "review this diff" --stdin < diff.txt
```

Use the [interactive TUI](/interactive-tui) when you want an ongoing session. Pass `--prompt` to open that TUI with the first prompt already started. Use `rho run` when you want a single answer for a script, hook, alias, pipeline, or CI job. Use [`rho acp`](/integrations/acp) when an editor host speaks Agent Client Protocol. That command does not change `rho run --output jsonl`.

```mermaid
flowchart LR
    prompt[Prompt args and optional stdin] --> run[rho run]
    run --> text[text: final answer on stdout]
    run --> jsonl[jsonl: event stream on stdout]
    run --> file[optional --output-file status]
    run --> code[Exit code]
```

`rho run` accepts prompt text as arguments and can append stdin with `--stdin`:

```text
Usage: rho run [OPTIONS] [PROMPT]...

Arguments:
  [PROMPT]...  Prompt text to send to the agent

Options:
      --stdin               Read additional prompt text from stdin. Required when
                            stdin is a pipe or redirected file; without it, those
                            redirects are rejected so prompt text is not dropped.
      --output-file <PATH>  Write a structured status/result file (JSON). With
                            text output, stream progress and assistant text to
                            stdout and end with a completion marker; the result
                            file is the durable final answer. With JSONL output,
                            stdout stays the event stream.
      --output <OUTPUT>     Select plain final-answer output or a JSON Lines event stream [default: text] [possible values: text, jsonl]
      --max-steps <N>       Override the model-step budget for this run
      --timeout <DURATION>  Cancel the run after this wall-clock duration
      --no-save             Do not save the run's session or its Rho and Claude
                            subagents' sessions, so none is left to export or
                            resume
      --detach              Start the run in the rho daemon, starting one if none
                            runs, and exit once its prompt is saved, printing the
                            session's id
      --worktree            Run in a new git worktree of the current directory's
                            repository, on a new branch
      --no-subagents        Do not expose the delegated-agent tools (agent/agents) to the model
      --agent <ID>          Select the agent definition used for this session or automation run
  -h, --help                Print help (see more with '--help')
```

Prompt text can come from arguments, `--stdin`, or both. A redirected pipe or
file on stdin without `--stdin` is an error (`rho run "review" < diff.txt` needs
`--stdin`). A terminal or null stdin does not require the flag.
`rho run` uses the same [tools and workspace](/tools-workspace) behavior as the TUI when tools are enabled. That includes [advisor mode](/configuration/advisor-mode): when `advisor_mode` is on and an advisor model is set, the run gets the `advisor` tool. It starts in the current working directory. Relative file paths resolve from that directory, but they can use parent components such as `../`; absolute paths can also read or modify files outside it when the model chooses those tools.

Use `rho --no-tools run "..."` to remove tool access. That flag does not suppress Rho's system prompt; add `--no-system-prompt` as well when you want only the raw prompt and model response (`rho --no-tools --no-system-prompt run "..."`). `rho run --no-tools` fails because `--no-tools` is not a `run` flag.

### Sessions, commands, and questions

Each `rho run` saves its session. Session lists, `/resume`, `/sessions`, `-c`,
ACP session lists, and `sessions` tool searches skip runs, so they don't crowd
your own sessions. The JSONL `run_started` line gives the run's session id. Use
it to open the run:

```bash
rho sessions export <ID>           # write its transcript
rho --resume <ID>                  # continue it in the TUI
rho sessions rename <ID> <TITLE>   # runs get no automatic title
```

[Detached runs](#running-in-the-daemon) are listed and titled like your own
sessions.

`rho run --no-save` leaves nothing to export or resume. Its Rho and
`claude-cli` subagents don't save either, but `antigravity` subagents and
workflow nodes still do. This is not a privacy mode. Providers
still receive requests, and usage records, logs, and hooks may keep their own
data.

Slash commands work as in an ACP session, including `/prompt:<name>`, MCP
prompts, `/init`, `/agent:<name>`, and `$skill` mentions. `/compact`,
`/workflow:<name>`, and TUI-only commands fail with exit code `2`.

Nobody answers questions during a run. The model gets no questionnaire tool,
and Rho declines other questions, such as an MCP server's elicitation. The run
continues.

### Automation output

Choose text when a script only needs the final answer. Choose JSONL when it needs progress or terminal state.

```mermaid
flowchart TD
    start[rho run] --> mode{--output}
    mode -->|text| final[One final answer on stdout]
    mode -->|jsonl| stream[JSONL event stream]
    stream --> terminal[turn_ended, then run_ended]
    final --> exit[Process exit code]
    terminal --> exit
```

The default `--output text` contract has not changed: `rho run` writes one final
assistant answer and a trailing newline to stdout. Reasoning, provider activity,
tool lifecycle events, diagnostics, and errors stay off stdout. Actionable errors
go to stderr and keep their detail (for example the line and column of a TOML parse error).
Authentication failures stay generic so credentials never appear on stderr or in
JSONL. This keeps command substitution, pipes, and redirected output stable.
When the model provider is down, a run may wait minutes to
[ask it again](/configuration#behavior); each wait over 4 seconds is a line on
stderr, or a `notice` event in JSONL. Bound the whole run with `--timeout`, or set
`provider_max_retries = 0` to fail at once.
Use `--output jsonl` when a script needs the session's events or terminal state:

```bash
rho run --output jsonl --max-steps 12 --timeout 20m \
  "implement the issue"

# Read the authoritative final answer.
rho run --output jsonl "summarize this repository" \
  | jq -r 'select(.event.type == "turn_ended") | .event.outcome.text // empty'
```

JSONL mode writes one JSON object per line and flushes each one. Every object
has `schema_version` (currently `2`), a `seq` counting up from 1, and a `type`:

| `type` | What it holds |
| --- | --- |
| `run_started` | `session` (the session id) and `workspace`. |
| `event` | `event`: one session event, in the [daemon protocol's format](/protocol#following-a-session). |
| `run_ended` | Always last: `reason`, `exit_code` (the [exit status](#exit-status)), and a `message` unless the run completed. If writing to stdout fails, the stream stops and the run exits 1. |

The session's last event is `turn_ended`. Its `outcome` says how the prompt
ended ([outcomes](/protocol#how-a-turn-ends)):

- `answered` carries the whole answer as `text`. Use it rather than joining
  `agent_message_chunk` text, because a provider retry restarts the reply.
- A timeout or a signal gives `cancelled`, and `run_ended` names the cause.

A run that fails before its session opens, such as on invalid configuration,
writes only `run_ended`.

Rho 2 wrote schema version `1`, with events such as `run.completed`. Scripts
that read those events need updating. Read the final answer from `turn_ended`,
as the `jq` example above does.

Tool calls include their input and output. Authentication errors name only the
provider, the auth, and how to log in, and provider diagnostics go to stderr.
Assistant text and tool output can contain workspace data, so don't send the
stream anywhere that shouldn't see it.

`--output-file` has a separate contract. It updates the existing mutable status
artifact used for delegated runs, while `--output jsonl` writes an immutable
event stream to stdout. You can use both at once.

With the default `--output text`, `--output-file` streams progress and assistant
text to stdout and ends with a completion marker such as
`[subagent run complete]`. That stdout mix is for live watching; scripts that
need only the final answer should omit `--output-file`, use `--output jsonl`, or
read the result file. With `--output jsonl`, stdout remains the JSONL event
stream and the result file is still updated.
A broken stdout pipe cancels the run and starts normal tool, subagent, and
managed-process cleanup. A timeout starts after CLI and configuration validation.
Cleanup can finish shortly after the deadline.

### Exit status

Exit codes are part of the automation contract:

| Code | Meaning |
| ---: | --- |
| `0` | Normal model completion, including an answer cut off at the provider's output token limit, which `rho run` notes on stderr |
| `1` | Authentication, provider, tool-host, output, or another run failure, including an answer the provider's content filter stopped |
| `2` | Invalid invocation or configuration, including no model set up |
| `124` | Timeout or model-step limit reached (default budget or `--max-steps`) |
| `130` | SIGINT, after cleanup |
| `143` | SIGTERM, after cleanup |

The JSONL `run_ended` gives a more exact `reason`, such as `completed`,
`max_steps`, `timeout`, `interrupted`, `authentication`, `provider_error`,
`tool_host_error`, `configuration_error`, `output_error`, or `other_error`.
[`rho attach`](#attaching-to-a-daemon-session) adds `cancelled` and
`detached`.
A failed tool call can still lead to a successful run if the model recovers.

For CI, save the stream as an artifact and use the process status for the main
result:

```yaml
- name: Run Rho
  shell: bash
  run: |
    set -o pipefail
    rho run --output jsonl --timeout 20m "review this change" \
      | tee rho-events.jsonl
- name: Upload Rho events
  if: always()
  uses: actions/upload-artifact@v4
  with:
    name: rho-events
    path: rho-events.jsonl
```

### Running in the daemon

`rho run --detach` starts the run in the [daemon](/daemon), prints the session
id, and exits. It starts the daemon if none is running. The turn keeps going
without a terminal. Use `rho attach` to follow it and answer its questions:

```bash
SESSION=$(rho run --detach --timeout 30m "migrate the config loader")
# Later, from any terminal:
rho attach "$SESSION"
```

A detached run differs from a foreground run:

- It uses the workspace's config. Flags that change config, such as `--model`,
  `--provider`, `--permission-mode`, `--config`, and `--save`, fail with exit
  code `2`. Set them in [config](/configuration) instead.
- `--output`, `--output-file`, `--max-steps`, and `--no-save` also fail.
- `--agent`, `--add-dir`, `--no-tools`, `--no-system-prompt`, and
  `--no-subagents` work, and the session keeps them when you reopen it.
- `/compact` and `/workflow:<name>` work.
- The session shows up in session lists and gets an automatic title.
- When `--timeout` runs out, the daemon cancels the turn, and `rho attach`
  exits with `124`.

### Running in a worktree

`rho run --worktree` gives the run its own git worktree on a new branch from
`origin`'s default branch, fetched first, or from `HEAD` when
[`git.worktree_from_remote`](/configuration#git) is off or the fetch fails, so
runs in the same repository don't overwrite each other's edits. It
works with or without `--detach`. The worktree lives under `~/.rho/worktrees/`,
and Rho prints its path and branch on stderr, and without `--detach` what the
branch started from. Outside a git repository, or in one with no commits
and no `origin` to start from, `--worktree` fails with exit code `2`.

#### Cleaning up worktrees

The daemon removes a worktree under `~/.rho/worktrees/`, and keeps its
branch, when all of these are true:

- Nothing uses it. No process has its working directory inside it now. For a
  daemon session's worktree, the session isn't open or running, and for the
  daemon's own pass hasn't been for a day. For any other worktree there, such
  as one from a `rho run --worktree` without `--detach` or one an agent made
  with `git worktree add`: no daemon job in it changed within a day, and its
  checkout hasn't moved (a commit, checkout, or reset) within a day.
  Reading files or running commands there without moving the checkout
  doesn't count as use once the process exits.
- For the daemon's own pass, a worktree on no branch has no commits that no
  branch or tag has, even when your branch has the same changes, as after a
  squash merge.
- For the daemon's own pass, no session that still exists worked in it, or in
  a folder in it, for a day: the worktree's own, a fork, or any other. If the
  daemon can't tell, the worktree stays.
- `git worktree lock` hasn't locked it.
- The worktree has no uncommitted or untracked changes, those `git status`
  doesn't show included: edits to files marked `assume-unchanged` or
  `skip-worktree`, and files in the folder of a submodule that isn't checked
  out.
- It holds no submodule or other git repository, no rebase, `git am`, merge,
  cherry-pick, revert or bisect is under way in it, and Rho can read all of it.
- The current `HEAD` of the checkout you started from, or `origin`'s default
  branch as last fetched, has the branch's changes. Regular, squash, and
  rebase merges all count, also once later commits edit the same lines.

Right before it removes the worktree, once nothing can reach the folder by its
path, Rho checks again that nothing uses it and that nothing in it changed.

Rho checks only local git and fetches nothing for cleanup. The next worktree
that starts from the remote fetches its default branch, and so does a `git
fetch` of your own. A squash merge whose base changed nearby lines first needs
git 2.38 or later to detect. Files git ignores, such as `.env` or
`node_modules`, go with the worktree, and Rho doesn't look inside folders git
ignores: a repository in one goes too. So do commits that only the worktree's
reflog names, such as ones you amended. A prune you run removes a worktree on
no branch once its changes are merged, and nothing keeps its own commits after
a squash or rebase merge. If the repository has a git clean filter, such as one
that strips the output from notebooks, what it left out of your commits goes
too.

If you reopen a daemon session later, the daemon restores its worktree on the
branch, also when you started the session in another one's worktree. A worktree
no session owns doesn't come back.

A folder there that holds worktrees of several repositories is
[one thing](/daemon#sessions-in-worktrees): it goes only when all of this is
true of every worktree in it, and it holds no files outside them. `status`
lists each of its worktrees on a line below it.

On Windows, Rho can't see which processes work in a worktree, so it keeps
those no session owns. To keep any worktree,
lock it with `git worktree lock`.

Other worktrees stay. After 14 days unused, `rho daemon status` and
the TUI's [list of sessions](/interactive-tui#all-sessions) mark a session's as stale. Merge what you want,
then [delete the worktree](#deleting-worktrees).

To see what the worktrees take, or to clean up now instead of waiting a day:

```bash
rho worktrees status            # each worktree's size and why it stays, then what a prune frees
rho worktrees prune             # remove clean, merged worktrees and say why the rest stay
rho worktrees prune --dry-run   # only list what it would do
```

`status` and `--dry-run` change nothing, so they need the daemon running. A
prune doesn't wait a day for a session's worktree, but it still keeps a
worktree no session owns whose checkout moved (a commit, checkout, or reset)
or whose daemon job changed within the last day: a session's new worktree
looks like one until the session finishes opening.

#### Deleting worktrees

`rho worktrees delete` deletes the worktrees you name, uncommitted changes and
all. Name them as `rho worktrees status` lists them, by folder name or path. It
first says what each one would lose, and asks:

```text
$ rho worktrees delete api-3fa2c1d0
fix the login page  api-3fa2c1d0  used 16 days ago  1.2 GiB
  loses 3 changed and 1 untracked file
  keeps branch rho/api-3fa2c1d0, with 2 commits found nowhere else
Files git ignores, such as build output and .env files, are deleted too.
Delete 1 worktree? [y/N]
```

- The branch always stays, with its commits. Delete it with `git branch -D`
  when you don't want it either. Commits checked out on no branch are lost, and
  the text says how many. Commits the worktree moved away from, such as ones you
  amended, aren't counted, and git keeps nothing that names them after.
- If you reopen the session, Rho adds its worktree back on the branch it had
  checked out, without the uncommitted changes.
  Reopening another session that worked in the folder, such as its forks, adds
  it back too. A worktree no session owns doesn't come back.
- A worktree that changed after Rho described it stays, and Rho asks again with
  what it holds now.
- Folders left over in `~/.rho/worktrees/` that are no longer git worktrees can
  be deleted too.
- A folder that holds worktrees of several repositories is deleted whole. Rho
  says what each of them loses, and how many files outside them go. One whose
  repository is gone or away is named, and doesn't come back with the session.
- `--yes` skips the question. Without a terminal to ask at, it is required.

A worktree stays when its session is open, running, or opening, when a process
works in it, when `git worktree lock` locked it, when it holds a submodule or
another git repository, when a rebase, `git am`, merge, cherry-pick, revert or
bisect is under way in it, since that may hold commits or changes nothing else
has, or when Rho can't read all of it.
If one of those you name can't be deleted, none is. Rho doesn't look inside folders git ignores: a
repository in one, such as a clone under `node_modules/`, is deleted with it.
Nor does it see a subagent that a `rho run` in the foreground gave its own
worktree, except while that runs a command there: check when a worktree was last
used. Nor does it see a program that works elsewhere but has a file open in the
worktree.

### Attaching to a daemon session

`rho attach <ID>` follows a daemon session until its turn ends. It then exits
with the [exit status](#exit-status) `rho run` would have. `ID` is a session id
or a job id, from any workspace. If no turn is running, it reports how the last
one ended.

```bash
rho attach "$SESSION"
rho attach "$SESSION" --output jsonl   # the same stream as rho run --output jsonl
```

In text mode, the conversation goes to stdout, and notices and questions go to
stderr. You answer them at the terminal, as
[Answering and steering](#answering-and-steering) describes. Ctrl+C detaches
and leaves the turn running.

| What happened | `run_ended` reason | Exit code |
| --- | --- | ---: |
| You pressed Ctrl+C, or sent SIGTERM | `detached` | `130`, or `143` for SIGTERM |
| A client cancelled the turn | `cancelled` | `1` |
| The daemon stopped before the turn ended | `interrupted` | `1` |
| A detached run hit its `--timeout` | `timeout` | `124` |

Pass a subagent's job id to watch its run. Watching is read-only, because the
run's questions go to the session that started it. Rho can't follow Claude
or Antigravity subagents, and the error names the session to attach to
instead.

`rho attach` fails with exit code `1` when no daemon is running, because it
never starts one. It also fails when another process, such as a foreground
`rho run` or Rho 2.x, has the session open.

#### Answering and steering

When the turn waits for input, `rho attach` shows the oldest open request. Type
your answer on the next line:

```text
rho: the turn waits for an approval to write /repo/note.txt
  1 allow once · 2 allow for session · 3 deny
```

- An approval takes `1`, `2`, or `3`. A plan approval takes the number of a
  permission mode, or the number for `keep planning`.
- For a question, type a choice's number, several numbers like `1,3` where
  allowed, or your own text. Enter takes the suggestion or skips an optional
  question. `/decline` closes the questions unanswered.
- If a request will [time out](/configuration#questionnaire-timeout),
  `rho attach` says when. Type `/hold` to make it wait for you.
- If another client answers first, `rho attach` says so and moves on.

When nothing is waiting, a typed line steers the turn. Rho adds it to the
turn's next model request. `/cancel` cancels the turn.

`rho attach` reads answers only when stdin is a terminal and it runs in the
foreground. Otherwise it prints the requests, and you answer them from another
Rho frontend. A script can pass `--input stdin` to write answers, but it must
wait for each request on stderr first. Rho drops a line written too early, or
uses it to steer the turn.

## `rho login`

Log in to a provider from the command line. Rho always prints the authorize URL, and opens a browser when one can appear. Headless or remote sessions skip the browser and use device-code when the provider has one. `--device-auth` forces device-code on a graphical session:

```bash
rho login openai-codex
rho login openai-codex --device-auth
rho login xai-oauth
```

API-key providers are usually easier to configure interactively with `/login` in the TUI or with their documented environment-variable override. See [authentication and models](/authentication-and-models) for provider-specific details.

## `rho update`

`rho update` looks up the latest Rho release and dispatches to the detected installation method. It asks GitHub's website first, which doesn't count against the GitHub API's hourly limit, and the API only when the website names no complete release. It never offers a release whose files for your machine aren't published yet. If the lookup fails, the error says why, such as no connection to GitHub, or that the limit is used up and when it ends.

- Cargo installs from crates.io get no new versions there, so `rho update` prints the command that [switches to the installer](/installation#switch-from-cargo) for you to run. Where the installer has no Rho, as on an Intel Mac, it runs `cargo install --git https://github.com/matthewyjiang/rho --tag <latest-tag> --locked rho-coding-agent`. Both add `--root <cargo-root>` when the current executable is from a non-default Cargo install root.
- mise installs run `mise upgrade --global <tool>` for the tool that installed the current executable, such as `github:matthewyjiang/rho`, found with `mise ls --installed --json`. mise keeps that tool's configured version request, so a pinned version stays pinned, and `--global` (mise 2026.10.7 or newer) ignores a project's own request for the same tool.
- pacman installs run `sudo pacman -Sy mjiang-extras/rho-coding-agent` so pacman can refresh package databases and sync only `rho-coding-agent` from `mjiang-extras`, without performing a full system upgrade. Pacman may prompt for your password.
- dnf installs, where rpm owns the running executable, run `sudo dnf upgrade --refresh rho-coding-agent`. `--refresh` expires cached repository metadata first, so a just-published release is visible. dnf may prompt for your password.
- Scoop installs show `scoop update; scoop update rho`, or `scoop update; scoop update -g rho` for global installs, so Scoop refreshes buckets before updating the package. `rho update` doesn't run it, because Scoop skips Rho while a `rho` runs from Scoop's folder, and `rho update` does. The daemon's update runs it for a non-global install ([The daemon and services](/installation#the-daemon-and-services)).
- install-script installs download the release's own install script to a temporary file and run it for that release (`RHO_VERSION`), with `RHO_INSTALL_DIR` set to the current executable directory.

On Windows, `rho update` runs no command and starts no shell. For an `install.ps1` install it updates itself: it downloads the release's `rho-x86_64-pc-windows-msvc.zip`, checks it against the published SHA-256 as `install.ps1` does, checks that the new `rho.exe` runs, and swaps it in. Windows won't overwrite a running program's file but lets it be renamed, so the running `rho.exe` is renamed to `rho.old-<n>.exe` in the same directory and the new one takes its name. If the new file can't be put in place, the old one is renamed back. A later `rho` command deletes the old file once nothing runs it. For Cargo, mise, and Scoop installs, `rho update` prints the update command for you to run.

A running [daemon](/daemon) moves to the new version without interrupting work. After a pacman, dnf, or install-script update, or a build with Cargo, on Windows too, the daemon restarts itself once nothing would be cut short. `rho update` reports the restart, or says what a busy daemon is waiting for. After a mise update, or before printing a Windows update command, `rho update` stops an idle daemon, so the next `rho` command starts the new one. For a busy daemon, it tells you what to run. See [The daemon and services](/installation#the-daemon-and-services).

Set `RHO_INSTALL_METHOD` to `cargo`, `pacman`, `dnf`, `scoop`, `scoop-global`, or `script` to override detection.

### Stable and the 4.0 beta

```sh
rho update --beta    # switch this machine to 4.0 beta releases and update
rho update --stable  # switch back to Stable
```

Add `--check` to either to see what it would install. On the beta, `rho update` installs the newest release, betas included, and 4.0.0 once it is out. With no beta out yet, `--beta` changes nothing but the choice, and the next `rho update` after one comes out installs it. `--stable` installs the newest stable release, even though it is older than the beta you have. No other update ever goes to an older version. Sessions used in the beta may not open in Stable. They stay saved and will open again in 4.0.

The choice is saved as `behavior.releases`: the beta once it is installed, and Stable before, so a switch back that fails leaves the beta you have but installs no newer one. Run it again to finish. Updates you start from a frontend, such as Rho UI, follow it too. Betas are only on GitHub, so the beta needs Rho from the install script, or built with Cargo where the installer has no Rho. With a package manager, `--beta` changes nothing and points to [Switching from a package manager](/installation#switching-from-a-package-manager).

To look up betas, Rho asks the GitHub API, which allows 60 requests an hour from one network address. If that fails, `rho update` says why and changes nothing.

### `rho update --check`

`rho update --check` reports which releases this machine follows, the latest one, the detected install method, and the update command without installing anything or touching the daemon. Add `--json` for one JSON object on stdout:

```json
{"current":"3.1.0","latest":"3.1.1","update_available":true,"method":"script","command":"RHO_INSTALL_DIR=... sh -c '...'","needs_terminal":false,"channel":"stable"}
```

`method` is `cargo`, `mise`, `pacman`, `dnf`, `scoop`, `scoop-global`, or `script`. `command` is `null` when no update is available. `channel` is `stable` or `beta`, the releases `latest` is from. `needs_terminal` is `true` when `rho update` cannot finish unattended: pacman and dnf ask for your sudo password, a Cargo install prints the command that switches to the installer, and on Windows, for every method but `script`, it only prints the command. The daemon's `rho/daemon/update/check` answers with the same fields for its own update, which differs in one case: on Windows it updates a `scoop` install itself, so `needs_terminal` is `false` there, unless a program runs from Scoop's Rho folder, which makes Scoop skip Rho. A `scoop-global` install needs an administrator, so `needs_terminal` stays `true` for it. For a Windows `script` install, `command` is the `install.ps1` command that updates by hand. When the release lookup fails, `--check` exits with status 1. `rho update` then goes on with the install method's command, pinned to `main`, except for a Windows `script` install, a build with Cargo and the beta: with no release to download or build, it changes nothing and exits with status 1 too.

## `rho uninstall`

```sh
rho uninstall                  # preserve local configuration and sessions
rho uninstall --purge          # also delete ~/.rho and its contents
rho uninstall --purge --dry-run # preview without prompting, stopping, or deleting
```

Rho lists the exact paths it will remove and asks for confirmation with `[y/N]`.
Enter, `n`, `no`, or end-of-input cancels. Only `y` or `yes` proceeds, ignoring
case. Unrecognized answers ask again. Ctrl+C at the prompt exits without deleting.
There is no confirmation-bypass flag.
Cancellation through the prompt exits successfully without changes; removal or
safety-check failures exit with an error.

Automatic executable removal is limited to the default Unix script-install
location, `~/.local/bin/rho`. Package-managed installations print manual uninstall
instructions instead. Custom installation paths and Windows executable removal
are also manual; Rho does not launch a background shell to delete itself.
`RHO_INSTALL_METHOD=script` does not authorize deletion of an arbitrary executable.
Package ownership takes precedence over install-method hints. Unconfirmed Cargo
metadata also prevents automatic executable removal.

`--purge` permanently removes `~/.rho`, including configuration, sessions,
installed user plugins, and file-backed credentials stored there. It can clean
that directory even when the executable requires manual removal. Linked cleanup
roots are refused, and links inside the data directory are removed without
following them into other directories. Uninstall runs before configuration
loading, so a broken config does not block cleanup.
The preview lists removals in execution order: data first, then the executable.
All targets are revalidated after confirmation and before any deletion. If the
data purge fails, the executable remains available to retry.

Uninstall also stops this Rho home's running [daemon](/daemon), which
interrupts any turns in progress. It also stops and disables any saved services for
[`rho mcp serve --http` or `rho daemon serve --http`](/daemon#running-as-a-service), then deletes their files
(`rho-mcp.service`, `rho-daemon-http.service`, `dev.rho.mcp.plist`,
`dev.rho.daemon-http.plist`, or on Windows the scheduled task
`\rho\rho-daemon-http` and its `rho-daemon-http.xml`, whose bridge it ends
too). Both steps run after you confirm and
before anything else is removed, also for package-managed installs. The preview
lists them. If Rho can't reach systemd, launchd or Task Scheduler, it still
deletes the files and tells you to stop the service yourself.

OS keyring entries, environment credentials, shell/PATH edits, shared `~/.agents`,
project files, and data outside `~/.rho` remain untouched. This includes a custom
`RHO_HOME` or external `--config` file. Log out of providers before uninstalling
or remove Rho's keyring entries with your OS credential manager. Deleting local
credentials does not revoke them remotely. Removal failures are reported, and
completed deletions are not rolled back.

## CLI reference

Rho accepts global options before an optional subcommand. Provider, model, auth, and reasoning selections apply to the current invocation; add `--save` to write them as the saved defaults. Security and session-control switches apply only to the current invocation.

### Global options

| Option | Description |
| --- | --- |
| `--provider <PROVIDER>` | Select the provider for the current session or run. |
| `--model <MODEL>` | Select a model. A provider/model name can be used when switching providers. |
| `--config <CONFIG>` | Read and save configuration at a specific path instead of `~/.rho/config.toml`. The interactive TUI refuses it; set `RHO_HOME` instead. |
| `--auth <AUTH>` | Select an auth profile and its matching provider profile: `api-key`, `codex`, `anthropic-api-key`, `google-api-key`, `github-copilot`, `xai-api-key`, `xai-oauth`, `moonshot-api-key`, `ollama-api-key`, `ollama-cloud-api-key`, `ollama-cloud-device`, `poolside-api-key`, `openrouter-api-key`, `openrouter-oauth`, `kimi-oauth`, `qwen-token-plan-api-key`, `meta-api-key`, `meta-muse`, `minimax-api-key`, `mistral-api-key`, `opencode-go-api-key`, or `opencode-api-key`. |
| `--reasoning <LEVEL>` | Select a reasoning level: `off`, `minimal`, `low`, `medium`, `high`, `xhigh`, or `max`. |
| `--save` | Persist `--provider`/`--model`/`--auth`/`--reasoning` overrides to the config file. |
| `--agent <ID>` | Select the agent definition for this session or automation run. See [subagents](/subagents). |
| `--no-system-prompt` | Do not send Rho's system prompt, including `AGENTS.md` and skill context. Current invocation only. Place before a subcommand. |
| `--no-tools` | Do not expose tools to the model. Current invocation only. Place before a subcommand: `rho --no-tools run "..."`. |
| `--no-subagents` | Do not expose the delegated-agent tools (`agent` / `agents`). Current invocation only. |
| `--add-dir <PATH>` | Add a directory to the workspace scope for this invocation. Repeatable. Relative paths resolve against the current directory and `~` expands to home. See [additional workspace directories](/tools-workspace#additional-workspace-directories). |
| `-R`, `--resume [<ID>]` | Resume a session by UUID or UUID prefix. Without an ID, start with the list of sessions. Interactive sessions only. |
| `-c`, `--continue` | Resume the most recent session in the current workspace. Starts a new session when the workspace has none. Interactive sessions only; cannot be combined with `--resume`. |
| `--no-save` | Keep an interactive conversation in memory without saving its transcript or prompts to shared history. Cannot be combined with `--resume` or `--continue`. Not a privacy mode; see [sessions](/sessions#sessions-without-saving). |
| `--prompt <PROMPT>` | Open the interactive TUI and immediately submit this prompt. Interactive sessions only. |
| `-h`, `--help` | Show help for Rho or a subcommand. |

### Commands

| Command | Description |
| --- | --- |
| `rho` | Start an interactive TUI session in the current working directory. Add `--prompt` to send the first message as the session opens. |
| `rho run [OPTIONS] [PROMPT]...` | Send one prompt, optionally append stdin, print the final answer, and exit. With `--detach`, start it in the daemon and exit at once; see [Running in the daemon](#running-in-the-daemon). |
| `rho attach [OPTIONS] <ID>` | Follow a daemon session's turn until it ends, and exit as it ended. See [Attaching to a daemon session](#attaching-to-a-daemon-session). |
| `rho acp [--t3code]` | Serve Agent Client Protocol over stdio for an editor host, running its sessions in the [daemon](/daemon). `--t3code` runs subagents as T3 Code child threads. See [ACP](/integrations/acp). |
| `rho workflow <COMMAND>` | Use `list`, `validate`, `plan`, `run`, `status`, `cancel`, or `resume <RUN_ID>` for a [durable workflow](/workflows). |
| `rho sessions list [--all-projects] [--search TEXT] [--limit N] [--json]` | List saved sessions for the current workspace, or every workspace with cwd context. |
| `rho sessions export <ID> [--output PATH] [--format html\|markdown\|json] [--force]` | Export a saved session transcript. Default path is under `$RHO_HOME/exports/` when `RHO_HOME` is set, otherwise `~/.rho/exports/`. |
| `rho sessions rename <ID> <TITLE>...` | Rename a session by UUID or prefix. See [sessions](/sessions#listing-renaming-exporting-and-deleting-sessions). |
| `rho sessions rm <ID>...` | Delete sessions by UUID or prefix. Cascades parent-linked subagent runs. See [sessions](/sessions#listing-renaming-exporting-and-deleting-sessions). |
| `rho sessions cleanup [--yes] [--force]` | Delete sessions whose recorded workspace directories no longer exist. Shows a confirmation unless `--yes` is set. |
| `rho login <PROVIDER>` | Authenticate a provider from a browser or device-code flow. Always prints the authorize URL. Headless sessions prefer device-code when available; `--device-auth` forces it. |
| `rho credential-store probe [os|file]` | Test a credential backend with a temporary secret. Defaults to `os`. |
| `rho credential-store set <BACKEND>` | Save `os` or `file` as the credential backend in config (`behavior.credential_store`). |
| `rho credential-store status` | Print the saved credential backend policy: `unset`, `os`, or `file`. |
| `rho extensions add <SOURCE> [--project] [--path <PATH>] [--ref <REF>] [--yes]` | [Copy an extension](/integrations/extensions#add-and-remove-extensions) from a repository or local path. It starts disabled. |
| `rho extensions update [NAME] [--yes]` | [Check for updates](/integrations/extensions#update-extensions) without installing anything, or give a name to review and apply one update. `--yes` requires a name. |
| `rho extensions remove <NAME> [--yes]` | Remove an unedited copy Rho added and keep its settings. |
| `rho extensions list` | List [extensions](/integrations/extensions) and their permissions without running them. |
| `rho extensions check <FILE> --command <COMMAND> [--failed]` | [Try a sample](/integrations/extensions#try-an-extension-without-running-commands) without enabling the file, starting programs or writing logs. |
| `rho extensions inspect <NAME>` | Show one extension's declaration and status. For `inspect`, `enable`, `disable`, `update` and `remove`, use the name (`rtk`) or qualify it (`user/rtk` or `project/rtk`) if both exist. |
| `rho extensions enable <NAME> [--yes]` | Review and enable an extension. |
| `rho extensions disable <NAME>` | Disable an extension without deleting its files. |
| `rho plugins list [--json]` | List discovered Agent Plugin packages (no package code execution). |
| `rho plugins inspect <NAME> [--json]` | Show one plugin package, components, and diagnostics. |
| `rho plugins install <SOURCE> [--scope user\|project] [--force]` | Copy a plugin package from a local path, GitHub link, or git URL into a managed root after validation. See [plugins](/integrations/plugins#installing-from-git). |
| `rho plugins link <PATH> [--scope user\|project] [--force]` | Symlink a local plugin package into a managed root after validation. |
| `rho plugins update [NAME]` | Refetch git-installed plugins and replace any whose ref moved. Omit `NAME` to update all of them. |
| `rho plugins enable <NAME>` | Enable a plugin for new sessions. |
| `rho plugins disable <NAME>` | Disable a plugin without deleting package files. |
| `rho plugins remove <NAME> [--yes]` | Remove a package from a managed root; keeps plugin data. |
| `rho daemon [run\|status [--json]\|stop]` | Run the per-user [daemon](/daemon) in the foreground, show its status, or stop it. `status` and `stop` exit with status 1 when no daemon is running. |
| `rho worktrees prune [--dry-run]` | Remove the worktrees under `~/.rho/worktrees/` that are clean and merged, keep their branches, and say why each other one stays. `--dry-run` changes nothing. See [Cleaning up worktrees](#cleaning-up-worktrees). |
| `rho worktrees status` | List each worktree under `~/.rho/worktrees/`, and each folder left there that is no longer one, largest first, with its size and whether a prune removes it, then the total and what a prune frees. Changes nothing. |
| `rho worktrees delete <WORKTREE>... [--yes]` | Delete the worktrees named, by folder name or path, with their uncommitted changes, after saying what each loses and asking. Their branches stay. See [Deleting worktrees](#deleting-worktrees). |
| `rho triggers [--json]` | List the [triggers](/tools-workspace/triggers) and where each stands. |
| `rho triggers add <NAME> <PROMPT>... [--every TIME\|--at HH:MM] [--once [TIMESTAMP]] [--check COMMAND] [--session ID] [--daily-limit COUNT] [--agent NAME] [--permission-mode MODE]` | Add a trigger, or replace the one of its name. [Run once](/tools-workspace/triggers#run-once) at a timestamp with an offset or on the first result of `--every` with `--check`. Put the prompt before `--once`: a value immediately after it must be a timestamp. Older daemons cannot edit triggers until the last one-time trigger is gone. Each run gets a new session in the current folder, or goes to the one `--session` names. `--daily-limit` sets [how often it may run](/tools-workspace/triggers#let-one-run-more-often), which only a person can. `--agent` and `--permission-mode` say [what each new session opens as](/tools-workspace/triggers#choose-the-agent-and-the-mode). From a session's shell, it is [that agent's](/tools-workspace/triggers#what-an-agent-may-do). |
| `rho triggers run <NAME> [--stdin]` | Run a trigger now. `--stdin` sends the text on stdin with the prompt and skips the check. |
| `rho triggers pause\|resume\|rm <NAME>` | Stop a trigger from running by itself, let it run again, or remove it. |
| `rho bot [NAME]` or `rho bot open [NAME]` | Open a [bot's chat](/bot#choose-a-bot) in the terminal. Use a name, a unique prefix or an ID. If a name matches a command, use `open NAME`. With several matches, pick one. Without a terminal, bare `rho bot` lists the bots. |
| `rho bot new [NAME] [--face FACE]` | Create a bot. If you omit the name, Rho asks in the terminal. |
| `rho bot settings [NAME]` | Edit the bot, its Discord connection and its channels in the terminal. |
| `rho bot list [--json]` or `rho bot --json` | List bots, IDs, channels and access. For scripts with several bots, use `rho bot --id ID` before the individual commands below. |
| `rho bot remove [NAME] [--yes]` | Delete a bot. Asks first unless you pass `--yes`. |
| `rho bot add --name <NAME> [--face FACE]` | Create a bot without Discord. Repeat to add another. |
| `rho bot [--id ID] add discord` | Put the bot on Discord: sign in as it, then choose a channel and who has access there. Without a terminal, reads the token from stdin and only signs in; exits with `75` when the bot is added but could not connect yet, which Rho keeps trying. |
| `rho bot [--id ID] chat` | Open your Rho chat with the bot in the terminal. |
| `rho bot [--id ID] set [--name NAME] [--face FACE]` | Change the bot's name or face. `--face` replaces any custom look. |
| `rho bot [--id ID] channel [add [CHANNEL]\|rm <CHANNEL> [--yes]]` | List the channels the bot can see, add one, or remove one with its conversations, after asking. |
| `rho bot [--id ID] access <CHANNEL> [<ACCOUNT> none\|ask\|work]` | Show who has access in a channel, or change it. |
| `rho bot [--id ID] lead <CHANNEL> [<SESSION>\|--rm]` | Show the designated local lead, set it by session ID or clear it. [Handoffs](/bot#message-an-existing-lead) need your approval by default. |
| `rho bot [--id ID] approval <CHANNEL> [work\|posts on\|off]` | Show what needs your approval in a channel, or change it: [work requests](/bot#work) or [posts from your Rho chat](/bot#your-rho-chat). |
| `rho bot [--id ID] mode <CHANNEL> [supervised\|allow_edits\|auto\|bypass]` | Show the [default mode](/bot#default-mode) of work from a channel, or change it. Bypass holds only for work you ask for. |
| `rho bot [--id ID] shell <CHANNEL> [on\|off]` | Show whether the bot may run commands in a channel, or change it. Off by default. See [Commands](/bot#commands). |
| `rho bot [--id ID] web <CHANNEL> [on\|off]` | Show whether the bot may use the web in a channel, or change it. Off by default. See [Web access](/bot#web-access) for the risks. |
| `rho bot [--id ID] can-read <CHANNEL> <FOLDER> [--rm]` | Let the bot read a folder for a channel, or no longer. `machine:folder` is one on a linked machine. |
| `rho bot [--id ID] rm [discord] [--yes]` | Delete the bot with everything Rho holds of it, or only take it off Discord, after asking. See [Delete it](/bot#delete-it). |
| `rho forge check [--host HOST] [--env NAME[=SOURCE]]... <PULL REQUEST> -- <COMMAND>...` | Check a [forge adapter](/integrations/forge-adapters#checking-an-adapter) against a pull request and name every field that doesn't match the format. Never changes the pull request. Exits 1 when anything is wrong. |
| `rho browser install` | Download the pinned chrome-headless-shell into `~/.rho/browser/`, verify it, and start it once to check that it runs here; with `[browser] executable` set, check that browser instead. When it cannot start, the error names the cause and the fix. See [Browser](/configuration#browser). |
| `rho doctor [--json]` | Run the same setup diagnostics as the interactive `/doctor` overlay and print a text report (or one JSON document). Root `--provider`, `--model`, `--auth`, and `--reasoning` apply to this invocation the same way they do for `rho run`. It also checks the [daemon](/daemon#checking-the-daemon) without starting one. Exits with status 1 when any check fails; warnings exit 0. |
| `rho update [--check [--json]] [--beta \| --stable]` | Update Rho using the detected installation method. `--check` only reports whether an update exists and how it would install. `--beta` and `--stable` switch this machine between [Stable and the 4.0 beta](#stable-and-the-4-0-beta). |
| `rho uninstall [--purge] [--dry-run]` | Preview and confirm uninstall; preserve local data unless `--purge` is given. |
| `rho help [COMMAND]` | Show help for Rho or a subcommand. |

Provider, model, auth, and reasoning options are described further in [authentication and models](/authentication-and-models) and [configuration](/configuration). For provider-specific automation caveats, see the [provider pages](/authentication-and-models#providers). For example, [GitHub Copilot](/providers/github-copilot#automation) needs a prior `/login` or a `GITHUB_COPILOT_TOKEN` override.

`--no-system-prompt`, `--no-tools`, `--no-subagents`, and `--agent` only affect the current invocation and are not written to config. `--no-system-prompt` and `--no-tools` are root options, so they must come before a subcommand (`rho --no-tools run "..."`). `--no-subagents`, `--agent`, and `--add-dir` are global and may appear before or after the subcommand. `--resume` and `--prompt` cannot be combined with a subcommand such as `run` or `update`. Workflow resume is a separate command: `rho workflow resume <RUN_ID>`.

