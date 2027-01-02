---
title: Files you wrote
---

For people who wrote extensions, plugins, hooks or config files by hand. Plugins and hooks need no changes. See [Moving to 4.0](/moving-to-4) for everything else.

## Settings from Rho 2

**What changed:** Rho 4.0 doesn't convert a `config.toml` from Rho 2. It exits without changing anything:

```text
/home/me/.rho/config.toml is from Rho 2.x; install and run Rho 3.46 once to convert it, then update to 4.0
```

**What to do:** Run Rho 3.46 once, then update. If you already ran Rho 3 with a writable config file, you're all set.

### Read-only config files, such as with Nix

**What changed:** Rho 3 still loaded read-only Rho 2 configs and printed what it would migrate on every start. Rho 4.0 refuses them.

**What to do:** Before updating, start Rho 3.46, apply the changes it prints to your config's source file, and restart until it prints none.

## Key names

**What changed:** Two old keybinding names in `[keybindings]` in `~/.rho/tui.toml` no longer work. Rho warns about them and falls back to the defaults.

| Old name | New name |
| --- | --- |
| `open_sessions` | `toggle_left_panel` |
| `open_background` | `toggle_right_panel` |

**What to do:** Rename them. Rho 3.46 reads the new names too.

## MCP servers

**What changed:** Rho resolves an MCP server's `command` only from absolute directories in your `PATH`, skipping relative entries such as `.` or `node_modules/.bin`.

**What to do:** If a server no longer starts, set its `command` to the program's full path.

## Extensions

### Project extensions

**What changed:** Rho no longer reads extensions from a project's `.rho/extensions`.

**What to do:** Move the file to `~/.rho/extensions`, or use a [project hook](/hooks).

### Names

**What changed:** An extension's `name` is limited to 64 characters and cannot contain control or invisible characters. Rho skips extensions that break this rule.

**What to do:** Shorten or clean the `name`, then run `rho extensions enable` with its file name to approve the edited file.

## Git hosts

**What changed:** `[forges]` in `config.toml` no longer does anything, and Rho no longer runs standalone adapter programs. Rho warns about the table on startup. It stays in the file, so Rho 3.46 still works.

**What to do:** Delete each entry after one of these steps:

- **GitHub Enterprise (`gh = ...`):** Sign in with `gh auth login --hostname HOST`. Rho finds `gh` on your `PATH`.
- **Your own Gitea or Forgejo server:** Sign in with `tea login add`. You no longer need your adapter if [what Rho reads](/configuration#git-hosts) is enough.
- **Any other adapter (`command = ...`):** Keep the program and copy [the wrapper script](/integrations/forge-adapters#ask-a-program) to `~/.rho/extensions`. Fill in the host, the program and what its `describe` prints. Check it with `rho forge check`, then turn it on in `/extensions`.

Previously, Rho checked every branch on hosts listed in `[forges]` automatically. For servers it knows only through a CLI sign-in, Rho waits until you ask for a pull request there.
