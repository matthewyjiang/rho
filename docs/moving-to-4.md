---
title: Moving to 4.0
---

If you update from Rho 3, you probably don't need to do anything. Your settings, sign-ins and sessions stay as they are. This page covers what changed for everyone. Read another page if it applies to you:

- You wrote extensions, plugins, hooks or config files by hand: [Files you wrote](/moving-to-4/files)
- You run `rho` from scripts or as a service: [Scripts and services](/moving-to-4/scripts)
- You build on `rho-sdk`, `rho-providers` or `rho-protocol`: [Rust crates and protocol](/moving-to-4/crates)

If you still use Rho 2, install Rho 3.46 and run it once before you update to 4.0 ([Upgrading to Rho 3](/upgrading-to-3)).

## Try the beta

```sh
rho update --beta
```

The beta requires Rho installed via the install script. If you installed Rho with a package manager, [switch first](/installation#switching-from-a-package-manager).

The daemon switches to 4.0 once nothing is running. To switch now (which stops running work), run `rho daemon restart`.

If you use Rho UI, switch there instead: **Settings → General → About → Releases** switches Rho UI and your machines together.

## Go back to 3.46

```sh
rho update --stable
rho daemon restart
```

The restart stops running work. Rho 3.46 uses the same settings, sign-ins and sessions. Until you return to 4.0, it doesn't list:

- **Worktrees created by 4.0.** Sessions in them still open, but `rho worktrees status` omits them and 3.46 won't clean them up.
- **Background processes still running from before you updated to 4.0.** They keep running.

Don't downgrade below 3.46. Older versions re-enable plugins you turned off.

## What changed for everyone

### Update everything that connects

**What changed:** Rho 4.0 and Rho 3 don't connect to each other. That goes for Rho UI and linked machines too.

**What to do:** Update Rho UI and Rho on every linked machine. Existing links and paired devices stay intact.

### A link can name the wrong machine

**What changed:** If you create a link string on a Rho 3 machine and use it on a 4.0 machine, the error wrongly says to update the 4.0 machine.

**What to do:** Update the Rho 3 machine, then link again with a new string.

### Some of Rho's files moved

**What changed:** In `~/.rho`, the daemon's log is now `state/logs/daemon.log`, and new worktrees go to `work/worktrees/`. Worktrees you already have stay in `worktrees/` until they are removed. Rho also moves its caches, locks and your `plugins.toml` into `state/`.

**What to do:** Nothing, unless your own scripts rely on the old paths. If so, update them, and have them check both worktree folders.

### T3 Code

**What changed:** `rho acp --t3code` is gone. Subagents now show as child sessions.

**What to do:** In T3 Code, change Rho's arguments from `acp --t3code` to `acp`.
