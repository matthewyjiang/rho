---
title: RTK
---

Parent: [Integrations](/integrations).

[RTK](https://github.com/rtk-ai/rtk) shortens shell output for the model. Rho no longer uses it automatically when `rtk` is on `PATH`. The old `[behavior].rtk` setting still loads but has no effect. You can remove it.

## Enable the extension

Install a version of RTK that supports `rtk rewrite`. Make sure `rtk` is on both Rho's `PATH` and your login shell's `PATH`. You don't need `rtk init` or shell hooks.

Save [rtk.star](https://github.com/matthewyjiang/rho/blob/main/extensions/rtk.star) as `~/.rho/extensions/rtk.star` (or `$RHO_HOME/extensions/rtk.star`). Read the file before enabling it. Like other [command extensions](/integrations/extensions), it uses an experimental API that may change.

```sh
rtk --version
rho extensions inspect user/rtk
rho extensions enable user/rtk
```

Confirm the programs and log locations when asked. The next agent shell command uses the extension, even in an open session. `rho extensions disable user/rtk` turns it off.

## What changes before approval

The extension runs `rtk rewrite` **before** approval. That program runs with your permissions. If it changes `git status` to `rtk git status`, the [permission check](/configuration/permissions), approval prompt and execution all use `rtk git status`. The tool card keeps `git status`. The classifier and [hooks](/hooks/protocol) see both. A deny hook should check `requested_command` when present as well as `shell_command`.

This applies to `bash` and `powershell`, including calls from [codemode](/tools-workspace/codemode), not `process start` or the inline shell. If the helper is missing or times out, Rho reports the problem and leaves the command alone.

## Get the full output

Every rewrite adds a note to the model's result because RTK may have omitted lines. To skip rewriting for one command, start it with `RTK_DISABLED=1;` in Bash or `$env:RTK_DISABLED=1;` in PowerShell. Rho's own [output limit](/configuration#tool-output-limit) still applies.

## Check output sizes

Run `rtk gain` for savings RTK measured and `rtk discover` for missed opportunities. For discovery the extension records each command as run, including commands it didn't rewrite, along with its error status and output size in spaces, not the output itself. **Command text can contain sensitive information.** Records go under `$CLAUDE_CONFIG_DIR/projects/` or `~/.claude/projects/`, in the project's `rho-sessions/` folder. Setting `RTK_DISABLED=1` in Rho's environment skips both rewriting and recording.
