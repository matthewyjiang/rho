<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/public/prompt-dark.png">
  <img src="docs/public/prompt.png" width="64" height="64" alt="">
</picture>

# Rho

[![Ask DeepWiki](https://deepwiki.com/badge.svg)](https://deepwiki.com/matthewyjiang/rho)

> [!IMPORTANT]
> **Rho 3 is out.** Sessions now keep running after you quit the TUI or close your editor. Upgrading from Rho 2? Read [Upgrading to Rho 3](https://matthewyjiang.github.io/rho/upgrading-to-3) first.

Rho runs coding agents on your own machines, with the model you choose. It's written in Rust and it's lightning fast. Use it in the terminal, in the [desktop app](https://github.com/matthewyjiang/rho-ui) or from [Discord](https://matthewyjiang.github.io/rho/bot#discord).

[![Rho terminal UI showing a request-ID middleware edit with read, edit, and test tool cards](docs/assets/rho-ui-demo.svg)](https://matthewyjiang.github.io/rho/interactive-tui)

## What you can do

- Quit the terminal while an agent works. The session runs in the [background](https://matthewyjiang.github.io/rho/daemon), and `rho --resume` takes you back to it.
- [Link your machines](https://matthewyjiang.github.io/rho/mesh), so an agent on your laptop can start sessions on your workstation.
- Use OpenAI, Anthropic, Gemini, Kimi, SpaceXSI, Copilot, OpenRouter, Ollama or [another provider](https://matthewyjiang.github.io/rho/authentication-and-models#providers), with an API key or a subscription such as ChatGPT or Copilot.
- Split work between [subagents](https://matthewyjiang.github.io/rho/subagents) on different models, including [Claude Code](https://matthewyjiang.github.io/rho/subagents/claude-cli).
- Add a [bot](https://matthewyjiang.github.io/rho/bot#discord) to your Discord server that answers questions about the projects you share with it.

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

[Rho UI](https://github.com/matthewyjiang/rho-ui) shows the same sessions in a window, next to their changes and pull requests. It runs on Linux, macOS and Windows.

[![A session in Rho UI fixing a bug: the turn's tool calls and reply, beside its change in the Changes panel](https://matthewyjiang.github.io/rho-ui/shots/work-steps.webp)](https://matthewyjiang.github.io/rho-ui/)

On macOS (Apple silicon) and Linux (x86_64):

```bash
curl -fsSL https://matthewyjiang.github.io/rho-ui/install.sh | sh
```

On Windows (x86_64), in PowerShell:

```powershell
irm https://matthewyjiang.github.io/rho-ui/install.ps1 | iex
```

If Rho isn't installed yet, Rho UI offers to do it. The [user guide](https://matthewyjiang.github.io/rho-ui/) covers the rest.

## Get started

Run `rho` in a project. The first time, it asks you to sign in and pick a model.

```bash
rho                                      # start a session
rho --resume                             # go back to one
rho run "summarize this repository"      # ask once and print the answer
```

By default, Rho runs commands and edits files without asking. Change that with a [permission mode](https://matthewyjiang.github.io/rho/configuration/permissions).

## Extend it

- Add tools with [MCP](https://matthewyjiang.github.io/rho/integrations/mcp), [OpenAPI](https://matthewyjiang.github.io/rho/integrations/openapi), [plugins](https://matthewyjiang.github.io/rho/integrations/plugins) and [skills](https://matthewyjiang.github.io/rho/skills).
- Run a prompt on a schedule or when something changes with a [trigger](https://matthewyjiang.github.io/rho/tools-workspace/triggers).
- Run your own programs on Rho's events with [hooks](https://matthewyjiang.github.io/rho/hooks), or a fixed series of steps as a [workflow](https://matthewyjiang.github.io/rho/workflows).
- Use Rho in Zed and other editors over [ACP](https://matthewyjiang.github.io/rho/integrations/acp).
- Build your own agents with the [Rust SDK](https://matthewyjiang.github.io/rho/sdk/).

## Docs

Read the documentation at <https://matthewyjiang.github.io/rho/>.

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for the guidelines.
