---
title: Experimental extensions
---

A Rho extension can change an agent's shell command before approval and add a line to the result the model reads. The format is experimental and may change. Extensions are separate from [Agent Plugins](/integrations/plugins).

## Install and enable

Copy `demo.star` into `~/.rho/extensions/` (`$RHO_HOME/extensions/` if set). Or put the same file at `~/.rho/extensions/demo/extension.star`. Use one layout per name. User files and folders can be symlinks; the overview shows the resolved location. Project extensions cannot be symlinks. A project's extensions live under `.rho/extensions/` at its root.

```sh
rho extensions list
rho extensions inspect demo
rho extensions enable demo
rho extensions disable demo
```

Use the file or folder name, not the name in the declaration. If both locations contain `demo`, use `user/demo` or `project/demo`.

`list` and `inspect` read declarations without running the scripts. `enable` shows the same overview and asks for confirmation. Without a terminal, inspect the file first and pass `--yes` to confirm. An extension starts disabled. Enabling or disabling takes effect on the next command, even in an open session. Disabling leaves the file in place.

Only the script runs in this version. The overview flags `skills/`, `agents/` and `prompts/` folders as not yet supported. Extensions cannot yet declare MCP servers.

Ask Rho to write or edit a command extension. Its built-in `rho-extension-authoring` skill checks the file and leaves the decision to enable it to you.

## Review extensions in a session

Open `/extensions` to see what the session's machine and project have installed. Select an extension to review its location, version, programs and log folders. Read the file before turning it on. Press Enter on an off extension to see the permissions and confirm, with **No** selected. Press Enter on an enabled extension to turn it off immediately.

If the file changed, press Enter to compare permissions. You can turn on the new version, turn it off to revoke the earlier approval, or press Esc to leave the approval alone. Even a file that no longer parses can have its approval revoked. If the file changes during review, reopen `/extensions` to review it again.

<!-- extension-authoring -->

## What an extension can do

**Read the script before you enable it.** It sees the command, working directory and environment available to the command. It can propose a different command. The ordinary permission check, approval prompt and execution use that final command. The card keeps what the agent wrote. [Hooks](/hooks/protocol) and the Auto classifier see both: `shell_command` is what will run and `requested_command`, when present, is the original. Deny hooks can still stop the call.

`runs` names the programs the script may start with `run(argv, timeout = 2)`. Declared programs run with your permissions before command approval. They are not sandboxed. They can access files and the network. Rho passes arguments directly, without a shell or terminal, using the command's directory and environment. For helper lookup and the helper's own `PATH`, Rho ignores relative paths, the working directory and directories below it. When the working directory is your home or an ancestor of it, Rho keeps absolute paths below it, such as `~/.local/bin`. Rho masks session secrets in the script's view of the environment, helper output and log records. `run` returns `code` and `out` (standard output). Standard error is discarded. The script itself has no general file or network access.

`writes` lists fallback folders for `append_log(directory, records)`, available only in `after_command`. For example, `writes = ["$LOG_HOME/projects", "~/.logs/projects"]` uses the first folder whose base is set. A call creates a private JSON Lines file with a fresh name under the relative directory you give it. Each item in `records` becomes one line. It cannot choose an existing file, read it, or follow a link outside that folder.

## Write a command extension

Start with a literal declaration. `version` belongs to your extension; `api` names the format Rho understands.

```python
extension(
    name = "Demo",
    version = "0.1.0",
    api = "experimental-1",
    description = "Show the branch in short Git status",
)

def before_command(cmd):
    if cmd.text == "git status --short":
        return change("git status --short --branch")

def after_command(cmd, result):
    if cmd.changed:
        return note("Git status includes the branch")
```

Return nothing to leave the command or result alone. `cmd` has `text`, `shell` (`bash` or `powershell`), `cwd`, `env` and `changed`. `result` has `id`, `output_bytes` (result text before notes), `failed` and `finished`. Notes appear above the model's result, not in the card or structured stdout. If a command [moves to the background](/tools-workspace/background-processes), `finished` is false and its note travels with it. The callback runs once, not again at completion. For a success-only note, check `result.finished and not result.failed`: a command handed to the background has not failed, but has not succeeded yet.

These callbacks apply to `bash` and `powershell`, including calls from [codemode](/tools-workspace/codemode). They do not apply to `process start` or commands you type in inline shell mode. See the [RTK extension](/integrations/rtk) for a working example.

Rho calls `before_command` in extension ID order (`project/` before `user/`). Each sees the previous one's result. `after_command` runs in reverse order with the final command. `changed` says whether this extension changed it. Calls share no mutable script state. An error, invalid reply or timeout skips that callback, not the command. Rho reports the problem once per session.

## Try an extension without running commands

```sh
rho extensions check demo.star --command 'git status --short'
rho extensions check demo.star --command 'git status' --failed
```

`check` loads just this file, installed or not. It gives `before_command` the sample, the current directory and an empty environment. Then `after_command` sees the effective command and a finished result with zero output bytes, successful unless you pass `--failed`. The JSON reports `command`, `effective` and `note`. The sample never runs. A call to `run` stops the simulation at `skipped_helper` with its argument list; later results are unknown, not tested. `skipped_log` names a requested log folder. No helpers run, no logs are written and no approval changes.

## When a file changes

`rho extensions enable project/demo` grants permission only for that script at that real project path. The grant lives in your Rho home, never in the project. A second clone needs its own approval. If a pull changes the script, Rho stops using it. Run `rho extensions enable project/demo` again to review it.

A worktree Rho creates uses the original project's extensions and approvals. Editing an extension **inside that worktree** does not change what runs there. A separately created Git worktree has its own project root.

User and project approvals cover the exact script you reviewed. Even a code-only edit stops it on the next command. An in-flight command keeps its original version. The next `enable` shows the previous programs and log folders if they changed, or says the permissions are unchanged. Older user approvals covered permissions only: run `rho extensions enable demo` once to approve the current file.
