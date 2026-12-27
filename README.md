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

- **Native Rust CLI**: Size-optimized release builds with a terminal-first interface.
- **Bring your own provider**: OpenAI, Kimi, SpaceXSI, Anthropic, Gemini, Copilot, Ollama, Ollama Cloud, OpenRouter, and more. Use API keys or subscription plans.
- **Agent orchestration**: Delegate work across providers, including [Claude Code agents](https://matthewyjiang.github.io/rho/subagents/claude-cli) backed by your Claude subscription. Setup: [agents and delegation](https://matthewyjiang.github.io/rho/subagents).
- **Embeddable SDK**: Build headless Rust agents with explicit providers, tools, sessions, and cancellation.

## Your tools, no setup

Rho comes with the developer tools you already use, integrated with no configuration.

- **Built-in [RTK](https://github.com/rtk-ai/rtk)**: when the `rtk` binary is on your PATH, Rho rewrites shell commands for you. No `rtk init`, no host hooks. Docs: [RTK](https://matthewyjiang.github.io/rho/integrations/rtk).
- **Built-in [Herdr](https://github.com/herdrdev/herdr)**: under Herdr, Rho reports agent state, restores sessions, and handles host image paste. No extra integration. Docs: [Herdr](https://matthewyjiang.github.io/rho/integrations/herdr).
- **Coding tools included**: read, edit, search, shell, web, skills, and workflows ship with Rho. Install, sign in, work.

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

Or with Scoop:

```powershell
scoop bucket add rho https://github.com/matthewyjiang/rho
scoop install rho
```

Or on Fedora 44 or newer (x86_64) with dnf:

```bash
sudo dnf config-manager addrepo --from-repofile=https://repo.matthewyjiang.com/mjiang-extras.repo
sudo dnf install rho-coding-agent
```

Or install from crates.io with Cargo:

```bash
cargo install rho-coding-agent
```

## Usage

```bash
rho
```

Sessions run in a per-user background [daemon](https://matthewyjiang.github.io/rho/daemon), so a turn keeps going after you quit the TUI. `rho --resume` reattaches to it.

For one-off prompts:

```bash
rho run "summarize this repository"
```

For a deterministic multi-step graph, see the
[workflow guide](https://matthewyjiang.github.io/rho/workflows).

## Docs

Read the documentation at <https://matthewyjiang.github.io/rho/>.

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for the guidelines.
