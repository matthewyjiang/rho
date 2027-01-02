---
title: Installation
---

Install the latest prebuilt Rho binary on Apple Silicon macOS and x86_64 Linux:

```bash
curl -fsSL https://matthewyjiang.github.io/rho/install.sh | sh
```

On Windows PowerShell:

```powershell
irm https://matthewyjiang.github.io/rho/install.ps1 | iex
```

The macOS and Linux installer writes to `$HOME/.local/bin` by default. The Windows installer writes to `%LOCALAPPDATA%\Programs\rho\bin` and adds that directory to your user `PATH`.

The prebuilt Linux binary needs glibc 2.28 or newer, as in Amazon Linux 2023, Debian 10, RHEL 8, and Ubuntu 20.04. `ldd --version` prints yours. On an older glibc, rho stops at startup with `version 'GLIBC_2.x' not found`. Rho 3.29.0 and earlier may need glibc 2.35.

The Linux install script needs `curl` or `wget`, `tar`, and `gzip`. The Amazon Linux 2023 container image has no `tar` or `gzip`, so install them first, as root:

```bash
dnf install -y tar gzip
```

On Linux, Rho uses the system's CA certificates for HTTPS. A minimal container may have none: sessions still open and a model server on plain HTTP works, but HTTPS requests fail. Install the `ca-certificates` package and open a new session. If push notifications, usage limits or images from a forge still fail then, run `rho daemon stop` and open Rho again. To use another bundle instead, set `SSL_CERT_FILE`, run `rho daemon stop` and open Rho again.

The credential backend stays unset, and Rho uses the OS store until you choose. The first interactive `/login` asks. Set `RHO_CREDENTIAL_STORE=os|file` during install, or later run `rho credential-store set os` or `rho credential-store set file`, to skip that picker. `file` is a local file protected by filesystem permissions, not encrypted at rest. See [where credentials live](/authentication-and-models#where-credentials-live).

```bash
curl -fsSL https://matthewyjiang.github.io/rho/install.sh | RHO_CREDENTIAL_STORE=file sh
```

```powershell
$env:RHO_CREDENTIAL_STORE = "file"; irm https://matthewyjiang.github.io/rho/install.ps1 | iex
```

You can also install Rho with [Scoop](https://scoop.sh/) on Windows:

```powershell
scoop bucket add rho https://github.com/matthewyjiang/rho
scoop install rho
```

Or install the manifest directly:

```powershell
scoop install https://raw.githubusercontent.com/matthewyjiang/rho/main/bucket/rho.json
```

`rho update` recognizes custom Scoop roots from `SCOOP` and `SCOOP_GLOBAL`, as well as the default Scoop layout. It prints the Scoop update command, including `-g` for global installs, rather than replacing a Scoop-managed binary with the standalone installer. It can't run that command itself, because Scoop skips an app while any of the app's programs run, and `rho update` is one of them. The daemon runs from its own copy, so an update a frontend asks the daemon for runs Scoop for you (see [The daemon and services](#the-daemon-and-services)).

Run `rho daemon stop` before `scoop uninstall rho`. A Scoop install's [daemon](#the-daemon-and-services) runs from a copy under `~/.rho/daemon/bin`, so Scoop does not see it and leaves it running. `rho uninstall` stops it for you.

To use a different directory, set `RHO_INSTALL_DIR`:

```bash
curl -fsSL https://matthewyjiang.github.io/rho/install.sh | RHO_INSTALL_DIR=/usr/local/bin sh
```

```powershell
$env:RHO_INSTALL_DIR = "$env:LOCALAPPDATA\Programs\rho\bin"; irm https://matthewyjiang.github.io/rho/install.ps1 | iex
```

To install a specific release, set `RHO_VERSION`. Accepted forms include `v0.9.0`, `0.9.0`, and the full release tag `rho-coding-agent-v0.9.0`:

```bash
curl -fsSL https://matthewyjiang.github.io/rho/install.sh | RHO_VERSION=v0.9.0 sh
```

```powershell
$env:RHO_VERSION = "v0.9.0"; irm https://matthewyjiang.github.io/rho/install.ps1 | iex
```

You can also install Rho with [mise](https://mise.jdx.dev/) from its GitHub releases:

```bash
mise use -g 'github:matthewyjiang/rho[version_prefix=rho-coding-agent-v]'
```

`rho update` recognizes mise installs, including `MISE_DATA_DIR` and `MISE_INSTALLS_DIR` overrides, and uses `mise upgrade --global` (mise 2026.10.7 or newer) for that tool instead of overwriting mise's copy with the standalone installer. `rho uninstall` prints the matching `mise unuse -g` command, which also removes versions no other config needs.

On Fedora (x86_64), install from the mjiang-extras dnf repository:

```bash
sudo dnf config-manager addrepo --from-repofile=https://repo.matthewyjiang.com/mjiang-extras.repo
sudo dnf install rho-coding-agent
```

The RPM is built on Fedora 44 and runs on Fedora 44 and newer. dnf checks the signatures on the package and the repository metadata. `rho update` recognizes the RPM and runs `sudo dnf upgrade --refresh rho-coding-agent` instead of overwriting `/usr/bin/rho` with the standalone installer, and `rho uninstall` prints `sudo dnf remove rho-coding-agent`.

### Build from source

If your platform has no prebuilt binary, such as Intel macOS, build the latest release from source with Cargo:

```bash
tag=$(curl -fsSLo /dev/null -w '%{url_effective}' https://github.com/matthewyjiang/rho/releases/latest)
cargo install --git https://github.com/matthewyjiang/rho --tag "${tag##*/}" --locked rho-coding-agent
```

`rho update` then builds each new release the same way.

That needs [Rust](https://rustup.rs) 1.92 or newer, and on Linux `pkg-config` and OpenSSL's development files, such as `pkg-config libssl-dev` on Debian and Ubuntu or `openssl-devel` on Fedora. The prebuilt Rho doesn't need them.

Run Rho directly:

```bash
rho
```

If Cargo's bin directory is not on your `PATH`, add it before running the [interactive TUI](/interactive-tui) or [automation commands](/automation-cli):

```bash
export PATH="$HOME/.cargo/bin:$PATH"
```

To switch an Intel Mac from an earlier standalone install to Cargo, delete the old binary so it does not shadow Cargo's copy. Use your `RHO_INSTALL_DIR` in place of `~/.local/bin` if you set one:

```bash
rm ~/.local/bin/rho
```

### Switch from Cargo

Rho 3.38 is the last version on crates.io, so a Rho from `cargo install rho-coding-agent` gets no newer one there. `rho update` in Rho 3.38 and earlier doesn't know that: it installs 3.38 at most, and then changes nothing. Switch to the installer once, on Apple Silicon macOS and x86_64 Linux:

```bash
script=$(curl -fsSL https://matthewyjiang.github.io/rho/install.sh) && RHO_INSTALL_DIR=~/.local/bin sh -c "$script" && ~/.local/bin/rho --version && cargo uninstall rho-coding-agent
```

On Windows, run `rho daemon stop` once its work is done, then in PowerShell:

```powershell
irm https://matthewyjiang.github.io/rho/install.ps1 | iex; if ($?) { cargo uninstall rho-coding-agent }
```

Your settings, logins and sessions stay. A running daemon stays on the old Rho until you run `rho daemon restart`, which interrupts work in progress. If you turned on the [service](/daemon#service), run `rho daemon service on` first, because it still names Cargo's `rho`.

On other platforms, [build the latest release](#build-from-source) over the old one. If mise installed `cargo:rho-coding-agent`, run `mise use -g 'github:matthewyjiang/rho[version_prefix=rho-coding-agent-v]'` and then `mise unuse -g cargo:rho-coding-agent`.

## Switching from a package manager

The [4.0 beta](/automation-cli#stable-and-the-4-0-beta) comes only from Rho's installer. pacman, dnf, Scoop, mise and Cargo have only stable releases. To get the beta on a machine where one of them installed Rho:

1. Install Rho with [the installer](/installation). Your settings, logins and sessions stay.
2. Remove the package manager's Rho, so only one is left: `sudo pacman -R rho-coding-agent`, `sudo dnf remove rho-coding-agent`, `scoop uninstall rho`, `mise unuse -g` with the tool's name, or `cargo uninstall rho-coding-agent`. On Windows, run `rho daemon stop` first, once its work is done.
3. Open a new terminal and check that `rho update --check` names the install script.
4. Run `rho update --beta`, then `rho daemon restart` once no work is in progress. If you turned on the [service](/daemon#service), run `rho daemon service on` before the restart.

Later, `rho update --stable` goes back to Stable. It keeps the installer's Rho.

## The daemon and services

Rho runs your sessions in a per-user [daemon](/daemon) that the first `rho` command starts. No install method adds a service or login item for it. The one optional service [keeps Rho running](/daemon#service). `rho daemon service on` installs it, as do setting up the bridge and pairing a device.

What an update does to a running daemon depends on how you installed Rho:

| Install method | After `rho update` |
| --- | --- |
| `install.sh`, a release archive on macOS or Linux, a build with Cargo, the Arch `PKGBUILD`, or the Fedora RPM | The daemon [restarts on the new binary](/daemon#upgrading-in-place) once no work would be cut short. `rho update` reports the restart or what the daemon waits for. |
| mise | `rho update` stops an idle daemon, and the next `rho` command starts the new one. If work is in progress, run `rho daemon restart` when it finishes. With the [service](/daemon#service) on, run `rho daemon service on` and then `rho daemon restart` from the new version. |
| Scoop | `rho update` stops an idle daemon and prints the update command to run. An update through the daemon runs that command itself (see below). The daemon runs from a copy under `~/.rho/daemon/bin`, so `scoop update` works while it runs, and the next `rho` command replaces the old daemon once it is idle. Scoop still skips Rho while a `rho` session or other `rho` command runs, so close those first. Updating from 3.3.0 or earlier also needs `rho daemon stop` first, because those daemons run from Scoop's app directory. |
| `install.ps1` or a release archive on Windows | `rho update` replaces `rho.exe` itself ([`rho update`](/automation-cli#rho-update)), and the daemon [restarts on the new binary](/daemon#upgrading-in-place) once no work would be cut short. Installing with `install.ps1` again still needs `rho daemon stop` first. |

An idle daemon has no queued, running, or waiting job, no session being opened, no login, runtime or guest page install under way, and no session with its own background process, subagent, or workflow. The table applies too when you update with a package manager or the install script.

A frontend can also ask the daemon to update Rho on its machine ([`rho/daemon/update`](/protocol#updating-rho-on-the-daemon-s-machine)), as Rho UI does for a machine it reaches over the bridge. The daemon updates as `rho update` would and moves to the new binary as the table says, with one addition on Windows: for a Scoop install in your own Scoop folder, the daemon runs `scoop update` (which refreshes Scoop's buckets, so the new release's manifest is seen) and then `scoop update rho` itself. Once no work would be cut short, the daemon stops, and the next `rho` command or Rho UI starts it from the new version. Two cases still need you at a terminal:

- Scoop skips Rho while any program runs from Scoop's Rho folder, such as a `rho` session, the [bridge](/bridge) (`rho daemon serve --http`), or a daemon you started there with `rho daemon run`. The daemon checks first. While one runs, the update answers with the command, as for a terminal, and its output names each program holding the folder. Close them and update again.
- A global Scoop install (`scoop install -g`) needs `scoop update -g rho` from an administrator's terminal, because Scoop refuses to update a global app without admin rights. The daemon doesn't ask for elevation, so it answers with that command instead.

`rho uninstall` stops the daemon, which interrupts running turns, and deletes saved HTTP services (`rho-mcp.service`, `rho-daemon-http.service`, `~/Library/LaunchAgents/dev.rho.mcp.plist`, or `~/Library/LaunchAgents/dev.rho.daemon-http.plist`). `--dry-run` lists what it would remove. Remove a service saved under another name, or installed system-wide, yourself. See [`rho uninstall`](/automation-cli#rho-uninstall).

## Claude Code binary (optional)

Agent definitions with `runtime: claude-cli`, daemon sessions on Claude Code, and a Claude Code advisor, need [`claude-agent-acp`](https://github.com/agentclientprotocol/claude-agent-acp). It is the Agent Client Protocol adapter for Claude Code and bundles its own Claude Code CLI, so a separate `claude` install is not needed. Rho does not ship it. It needs [Node.js](https://nodejs.org):

```bash
npm install -g @agentclientprotocol/claude-agent-acp
```

`bun add -g @agentclientprotocol/claude-agent-acp` installs it too, but the adapter is a Node.js script, so Bun alone can't run it. Confirm with `claude-agent-acp --cli --version`.

A frontend such as Rho UI can also ask the daemon to install it ([`rho/runtime/install`](/protocol#installing-a-runtime)). The daemon runs your npm but keeps this copy to itself, in `~/.rho/runtimes/claude-agent-acp` (under `$RHO_HOME` if you set it; about 400 MB), so it needs no write access to your global npm folder and changes nothing in it. Rho uses an adapter on `PATH` first and its own copy only when there is none. Rho doesn't update its copy by itself. To update it:

```bash
npm install -g --prefix ~/.rho/runtimes/claude-agent-acp @agentclientprotocol/claude-agent-acp
```

To remove it, delete that folder.

Rho's copy is not on your own `PATH`. To run it yourself, use `~/.rho/runtimes/claude-agent-acp/bin/claude-agent-acp` (on Windows, `claude-agent-acp.cmd` in that folder).

Sign in from Rho with `/login claude-code` (terminal handoff; Claude Code stores the credential). Details: [Claude Code runtime sign-in](/authentication-and-models#claude-code-runtime-sign-in) and [Claude Code as a runtime](/subagents/claude-cli).

## Antigravity CLI (optional)

Agent definitions with `runtime: antigravity`, and daemon sessions on Antigravity, need Google's `agy` CLI, version 1.5.0 or later, on `PATH`; Rho runs its built-in ACP server, `agy acp`. Rho does not ship or install it. Install it from [Google's releases](https://github.com/google-antigravity/antigravity-cli/releases) (update with `agy update`), then confirm with `agy --version`. Sign in from Rho with `/login antigravity` (terminal handoff to `agy acp --login`; agy stores the credential). Details: [Google Antigravity as a runtime](/subagents/antigravity).

Earlier Rho releases downloaded a separate `agy_acp_server` into `~/.rho/runtimes/antigravity-acp/`. Rho no longer uses it; delete that directory to reclaim about 1 GB.

Next, configure [authentication and models](/authentication-and-models). To embed Rho as a headless Rust library instead of installing the CLI, start with [SDK installation and support](/sdk/installation).
