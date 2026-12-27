<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/public/prompt-dark.png">
  <img src="docs/public/prompt.png" width="64" height="64" alt="">
</picture>

# Rho

[![Ask DeepWiki](https://deepwiki.com/badge.svg)](https://deepwiki.com/matthewyjiang/rho)

> [!IMPORTANT]
> **Rho 3 is out.** Sessions now keep running after you quit the TUI or close your editor. Upgrading from Rho 2? Read [Upgrading to Rho 3](https://matthewyjiang.github.io/rho/upgrading-to-3) first.

Rho is a lightning-fast home for your coding agents, written in Rust. Run as many as you like, across all your machines and with any model, from the terminal, the [desktop app](https://github.com/matthewyjiang/rho-ui) or [Discord](https://matthewyjiang.github.io/rho/bot).

[![Rho terminal UI showing a request-ID middleware edit with read, edit, and test tool cards](docs/assets/rho-ui-demo.svg)](https://matthewyjiang.github.io/rho/interactive-tui)

## Why Rho

- **It keeps working.** Sessions run in the background, so an agent carries on after you quit the terminal or close the app. [Pick it up again](https://matthewyjiang.github.io/rho/sessions#resuming-a-session) from either one.
- **All your machines.** [Link your computers](https://matthewyjiang.github.io/rho/mesh) once, and agents on one can start and talk to sessions on the others.
- **Any model.** Use OpenAI, Anthropic, Gemini, Kimi, SpaceXSI, Copilot, OpenRouter, Ollama and [more](https://matthewyjiang.github.io/rho/authentication-and-models#providers), with an API key or a subscription you already have.
- **Agents that work together.** Hand work to [subagents](https://matthewyjiang.github.io/rho/subagents), each with its own model, or give a [lead](https://matthewyjiang.github.io/rho/subagents#leading-a-goal) a goal and let it run the sessions that get there. [Claude Code](https://matthewyjiang.github.io/rho/subagents/claude-cli) can be one of them.
- **A bot of your own.** Talk to [your bot](https://matthewyjiang.github.io/rho/bot) in Rho, and let friends ask it things in the Discord channels you choose.
- **Fast.** Rho is a single native program, written in Rust.

## Install

Install on macOS and Linux:

```bash
curl -fsSL https://matthewyjiang.github.io/rho/install.sh | sh
```

The Linux binary is x86_64 and needs glibc 2.28 or newer, as in Amazon Linux 2023, Debian 10, RHEL 8, and Ubuntu 20.04. See [Installation](https://matthewyjiang.github.io/rho/installation).

On Windows PowerShell:

```powershell
irm https://matthewyjiang.github.io/rho/install.ps1 | iex
```

<details>
<summary>Scoop, Fedora and Cargo</summary>

With Scoop:

```powershell
scoop bucket add rho https://github.com/matthewyjiang/rho
scoop install rho
```

On Fedora 44 or newer (x86_64) with dnf:

```bash
sudo dnf config-manager addrepo --from-repofile=https://repo.matthewyjiang.com/mjiang-extras.repo
sudo dnf install rho-coding-agent
```

From crates.io with Cargo:

```bash
cargo install rho-coding-agent
```

</details>

## Rho UI, the desktop app

[Rho UI](https://github.com/matthewyjiang/rho-ui) shows the same sessions in a window, on Linux, macOS and Windows. Start one in the terminal and finish it in the app, or the other way around.

[![A session in Rho UI fixing a bug: the turn's tool calls and reply, beside its change in the Changes panel](https://matthewyjiang.github.io/rho-ui/shots/work-steps.webp)](https://matthewyjiang.github.io/rho-ui/)

On macOS (Apple silicon) and Linux (x86_64):

```bash
curl -fsSL https://matthewyjiang.github.io/rho-ui/install.sh | sh
```

On Windows (x86_64), in PowerShell:

```powershell
irm https://matthewyjiang.github.io/rho-ui/install.ps1 | iex
```

It offers to install Rho if you don't have it yet. See its [user guide](https://matthewyjiang.github.io/rho-ui/).

## Get started

Open Rho in a project. The first time, it helps you sign in and pick a model:

```bash
cd my-project
rho
```

Come back to a session later, even one that is still working:

```bash
rho --resume
```

Ask one thing and get the answer, such as in a script:

```bash
rho run "summarize this repository"
```

Out of the box, Rho runs commands and edits files without asking. [Permission modes](https://matthewyjiang.github.io/rho/configuration/permissions) change that.

## Make it yours

- **Connect tools:** [MCP servers](https://matthewyjiang.github.io/rho/integrations/mcp), [OpenAPI](https://matthewyjiang.github.io/rho/integrations/openapi), [plugins](https://matthewyjiang.github.io/rho/integrations/plugins) and [skills](https://matthewyjiang.github.io/rho/skills).
- **Automate:** [triggers](https://matthewyjiang.github.io/rho/tools-workspace/triggers) run a prompt on a schedule or when something changes, [hooks](https://matthewyjiang.github.io/rho/hooks) run your own programs, and [workflows](https://matthewyjiang.github.io/rho/workflows) run a fixed set of steps.
- **Use your editor:** Rho runs in Zed and other editors [over ACP](https://matthewyjiang.github.io/rho/integrations/acp).
- **Build on it:** the [Rust SDK](https://matthewyjiang.github.io/rho/sdk/) runs agents inside your own program.
- **Already using them?** Rho works with [RTK](https://matthewyjiang.github.io/rho/integrations/rtk) and [Herdr](https://matthewyjiang.github.io/rho/integrations/herdr) without any setup.

## Docs

Read the documentation at <https://matthewyjiang.github.io/rho/>.

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for the guidelines.
