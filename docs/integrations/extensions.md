---
title: Experimental extensions
---

A Rho extension can rewrite a shell command before approval, ask you to approve or stop a command, and add a line to the result the model reads. The format is experimental and may change. Extensions are separate from [Agent Plugins](/integrations/plugins).

## Add and remove extensions

Use **Add extension…** in `/extensions` or run one of these commands:

```sh
rho extensions add rtk                      # From matthewyjiang/rho-extensions
rho extensions add owner/repo               # List the choices at the top level
rho extensions add owner/repo/demo          # Choose demo.star or demo/extension.star
rho extensions add https://github.com/owner/repo --path tools/demo --ref v1
rho extensions add ./demo.star              # Copy a local file
rho extensions add ./demo/ --project        # Copy a folder into this project
```

Use the Git repository URL, not a link to a file or branch on the web. Leave credentials out of the URL. Use the CLI for `--path` and `--ref`. Rho fetches the repository for review and again to check that the copy still matches when you confirm. Local paths are on the session's machine. The source must not contain symlinks.

Review the source, location and permissions. Rho adds a **disabled copy** for your user unless you choose **Only this project**. It won't replace or take over an existing copy. Read the installed file before you enable it.

To remove a copy Rho added, select **Remove** in its actions or run `rho extensions remove demo`. Rho checks the entire folder for edits, including extra files. If anything changed, move your work somewhere safe and remove the copy yourself. Removal revokes approval but keeps settings. Without a terminal, `add` and `remove` need `--yes` to confirm.

## Update extensions

```sh
rho extensions update          # Check all copies Rho added; install nothing
rho extensions update demo     # Review one update and decide whether to install it
```

Or open `/extensions`, select a copy Rho added and choose **Update**. Rho checks only when you ask. It uses the original file or folder, or the same Git repository, path and ref. A pinned commit stays pinned. If the package is identical, Rho reports it as up to date without rewriting it.

Check the programs and log folders first. The review compares the versions and commits, links to the changes on GitHub when available, and tells you if only companion files changed. The version number alone doesn't decide whether there's an update.

**Update** confirms the exact copy and, if the extension is on, approves its new permissions in the same step. An extension that's off stays off. Your settings stay in place. If the source, installed copy or approval changes during review, start again. Rho won't overwrite edits, including changes to other files in the folder. To keep your changes and get a fresh copy, move the file or folder out of the extensions directory and add the extension again. If an interrupted update left the previous copy in a temporary folder, `rho extensions list` shows where to find it. The temporary copy can't run.

Without a terminal, use `rho extensions update demo --yes` to accept the update without prompting. You can't use `--yes` with the check-all command. Files you placed yourself and files shipped with Rho are not update targets.

## Install and enable

To manage the files yourself, copy `demo.star` into `~/.rho/extensions/` (`$RHO_HOME/extensions/` if set). Or put the same file at `~/.rho/extensions/demo/extension.star`. Use one layout per name. User files and folders can be symlinks; the overview shows the resolved location. Project extensions cannot be symlinks. A project's extensions live under `.rho/extensions/` at its root.

```sh
rho extensions list
rho extensions inspect demo
rho extensions enable demo
rho extensions disable demo
```

Rho displays an extension by its `name` (up to 64 characters). Commands such as `rho extensions enable rtk` use its file or folder name. If two extensions share a `name`, Rho shows their file or folder names too. If both locations contain `demo`, use `user/demo` or `project/demo`.

`list` and `inspect` read declarations without running the scripts. `enable` shows the same overview and asks for confirmation. Without a terminal, inspect the file first and pass `--yes` to confirm. An extension starts disabled. Enabling or disabling takes effect on the next command, even in an open session. Disabling leaves the file in place.

Only the script runs in this version. The overview flags `skills/`, `agents/` and `prompts/` folders as not yet supported. Extensions cannot yet declare MCP servers.

Ask Rho to write or edit a command extension. Its built-in `rho-extension-authoring` skill checks the file and leaves the decision to enable it to you.

## Built-in extensions

Rho comes with extensions for Codeberg and Gitea (`gitea`) and GitCafe (`gitcafe`) to show pull requests from those hosts. They're on from the start. Turn one off with `rho extensions disable gitea` or in `/extensions` to stop reading its hosts. Built-in extensions update with Rho; `rho extensions update` leaves them alone.

To use your own version, put a file with the same name in `~/.rho/extensions/`, such as `gitea.star`. It replaces the built-in one right away and stays off until you turn it on. Delete your file to return to the built-in one.

To connect another host, write a [Git host script](/integrations/forge-adapters#git-host-scripts) and turn it on like any other extension. Only user extensions can connect Git hosts, not project extensions. If your extension handles a host a built-in one also connects to, Rho uses yours. An entry under `[forges]` in `config.toml` wins over both.

## Review extensions in a session

Open `/extensions` to see what the session's machine and project have installed. Select an extension to review its location, version, programs and log folders. Read the file before turning it on. If the extension is built in, was added by Rho or has settings, Enter opens its actions. Otherwise press Enter on an off extension to see the permissions and confirm, with **No** selected. Press Enter on an enabled extension to turn it off immediately.

If the file changed, press Enter to compare permissions. You can turn on the new version, turn it off to revoke the earlier approval, or press Esc to leave the approval alone. Even a file that no longer parses can have its approval revoked. If the file changes during review, reopen `/extensions` to review it again.

<!-- extension-authoring -->

## What an extension can do

**Read the script before you enable it.** It sees the command, working directory and environment available to the command. It can propose a different command. The ordinary permission check, approval prompt and execution use that final command. The card keeps what the agent wrote. [Hooks](/hooks/protocol) and the Auto classifier see both: `shell_command` is what will run and `requested_command`, when present, is the original. Deny hooks can still stop the call.

`runs` names the programs the script may start with `run(argv, timeout = 2)`. Declared programs run with your permissions before command approval. They are not sandboxed. They can access files and the network. Rho passes arguments directly, without a shell or terminal, using the command's directory and environment. For helper lookup and the helper's own `PATH`, Rho ignores relative paths, the working directory and directories below it. When the working directory is your home or an ancestor of it, Rho keeps absolute paths below it, such as `~/.local/bin`. Rho masks session secrets in the script's view of the environment, helper output and log records. `run(argv, timeout = 2, stdin = text)` sends `text` to the program's standard input. `run` returns `code` and `out` (standard output). Standard error is discarded. `json.decode(text)` and `json.encode(value)` parse and format JSON, such as a helper's output. The script itself has no general file or network access.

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

Return nothing to leave the command or result alone. `cmd` has `text`, `shell` (`bash` or `powershell`), `cwd`, `env`, `settings` and `changed`. `result` has `id`, `output_bytes` (result text before notes), `failed` and `finished`. Notes appear above the model's result, not in the card or structured stdout. If a command [moves to the background](/tools-workspace/background-processes), `finished` is false and its note travels with it. The callback runs once, not again at completion. For a success-only note, check `result.finished and not result.failed`: a command handed to the background has not failed, but has not succeeded yet.

`before_command` and `after_command` apply to `bash` and `powershell`, including calls from [codemode](/tools-workspace/codemode). They do not apply to `process start` or commands you type in inline shell mode. `guard_command` covers `bash`, `powershell`, and `process start` (see **Guard commands** below). See the [RTK extension](/integrations/rtk) for a working example.

Rho calls `before_command` in extension ID order (`project/` before `user/`). Each sees the previous one's result. `after_command` runs in reverse order with the final command. `changed` says whether this extension changed it. Calls share no mutable script state. For `before_command` and `after_command`, an error, invalid reply, or timeout skips that callback, not the command. Rho reports the problem once per session.

## Guard commands

Define `guard_command(cmd)` to ask for approval or stop a command before it runs. Return nothing to leave the decision to Rho, `ask(reason)` to require human approval, or `stop(reason)` to deny the command outright.

```python
extension(
    name = "Lab GPU",
    version = "0.1.0",
    api = "experimental-1",
    description = "Ask before starting CUDA training jobs",
)

def guard_command(cmd):
    if cmd.text.startswith("python train.py ") and "--device cuda" in cmd.text:
        return ask("Training takes the lab GPU. Is it free?")
```

Use `stop(reason)` when a command shouldn't run at all, such as `return stop("This workspace is for simulation. Use sim:=true.")`.

`guard_command` runs after all `before_command` rewrites in extension ID order (`project/` before `user/`). Every guard sees the same final `cmd.text`, `shell`, `cwd`, filtered `env`, and `settings`. It cannot rewrite commands or override a policy denial, Plan mode, or a deny hook.

- **Ask:** Rho collects every guard's reason and shows one approval prompt with the final command. Guard asks go straight to a person, even in Auto or Bypass mode. Approving for the session covers the same command and asking guards; guards still run each time, so a `stop` always wins. If no one is available to approve (such as an unattended `rho run`), Rho denies the command instead of running it.
- **Stop:** Returns a denied tool result immediately with the guard's reason and no approval prompt.
- **Scope:** Applies to Rho's `bash`, `powershell`, and `process start` commands on the executing machine before launch, including codemode, `rho run`, and Rho subagents. Already-running jobs, inline `!`, channel sandboxes, workflow commands, extension helpers, other tools, and other runtimes' own tools are not checked.
- **Text check, not containment:** Guards inspect the command text, not shell semantics, aliases, or child processes. Use them to catch direct invocations, not to contain untrusted code.
- **Fails closed:** Unlike `before_command` and `after_command`, an enabled guard blocks affected commands if the file is missing, edited, unreadable, has invalid settings, errors, times out, or returns an invalid reply. Review it in `/extensions` or disable it with `rho extensions disable <id>`, then retry.

## Extension settings

Declare settings in `extension()` as literals. For example, add this argument to the command extension declaration:

```python
    settings = [
        setting(name = "show_note", type = "bool", default = True,
                description = "Explain changes to Git status"),
    ],
```

Then use `if cmd.changed and cmd.settings["show_note"]:` in `after_command`. Each command reads the settings once. Both callbacks see the same values, even if someone saves an edit while the command runs. `rho extensions check` uses the declared defaults, not your saved settings.

Each setting needs a unique name, a `type` (`"bool"`, `"int"` or `"string"`), a matching `default` and a description. Strings may also specify `choices = ["short", "full"]`; include the default in the list. Use signed 64-bit integers. **Don't store secrets here.** The values are plain text, visible to the extension and clients that can list it. Don't use a setting to select a program or log folder outside `runs` or `writes`.

Open `/extensions`, select the extension and choose **Settings**. Toggle a boolean, pick a choice or type a value. To reset, toggle back to the default, choose **Default** from the list, or clear the input and press Enter. Saving doesn't turn the extension on or change its permissions. An invalid override stops the extension until you reset or correct the value. Rho keeps settings no longer in the declaration and lists their names as unused. If an update removes all settings, the extension no longer reads that file. `/extensions` still reports file errors, but they no longer stop the extension.

Rho stores only overrides, outside the package and `config.toml`. A user extension uses `$RHO_HOME/state/extensions/user/<name>/settings.toml`. A project extension uses `$RHO_HOME/state/extensions/project/<project>-<key>/<name>/settings.toml`. The key identifies the real project root, just like approvals. The settings page and `rho extensions inspect <name>` show the exact path, and you can edit the file by hand. An override for the example above is one TOML line: `show_note = false`.

## Try an extension without running commands

```sh
rho extensions check demo.star --command 'git status --short'
rho extensions check demo.star --command 'git status' --failed
```

`check` loads just this file, installed or not. It gives `before_command` the sample, the current directory and an empty environment. Then `after_command` sees the effective command and a finished result with zero output bytes, successful unless you pass `--failed`. The JSON reports `command`, `effective` and `note`. The sample never runs. A call to `run` stops the simulation at `skipped_helper` with its argument list; later results are unknown, not tested. `skipped_log` names a requested log folder. No helpers run, no logs are written and no approval changes. If the file defines `guard_command`, `check` evaluates it against the effective command and reports its decision (`ask` or `stop` and its reason) without running the command.

## When a file changes

`rho extensions enable project/demo` grants permission only for that script at that real project path. The grant lives in your Rho home, next to the extension's settings in `state/extensions/`, never in the project. A second clone needs its own approval. If a pull changes the script, Rho stops using it. Run `rho extensions enable project/demo` again to review it.

A worktree Rho creates uses the original project's extensions and approvals. Editing an extension **inside that worktree** does not change what runs there. A separately created Git worktree has its own project root.

User and project approvals cover the exact script you reviewed. Even a code-only edit stops it on the next command. An in-flight command keeps its original version. The next `enable` shows the previous programs and log folders if they changed, or says the permissions are unchanged. Older user approvals covered permissions only: run `rho extensions enable demo` once to approve the current file.
