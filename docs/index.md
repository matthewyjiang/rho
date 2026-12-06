---
title: Rho
description: A fast Rust agent harness with a small footprint and opinionated defaults.
template: splash
editUrl: false
lastUpdated: false
prev: false
next: false
hero:
  title: Rho
  tagline: A fast Rust agent harness with a small footprint and opinionated defaults.
  actions:
    - text: Get started
      link: /rho/getting-started
      icon: right-arrow
    - text: Rust SDK
      link: /rho/sdk/
      variant: minimal
---

**Rho 3 is out.** Sessions keep running after you quit. Upgrading from Rho 2? [Read the upgrade guide](/upgrading-to-3).

Orchestrate agents across providers, including [Claude Code agents on your Claude subscription](/subagents/claude-cli). [Set up agents](/subagents).

```sh
curl -fsSL https://matthewyjiang.github.io/rho/install.sh | sh
```

<figure>
  <a href="/rho/interactive-tui">
    <img class="dark:sl-hidden" src="/rho/assets/rho-ui-demo-light.svg" width="1008" height="848" alt="Rho terminal UI showing a request-ID middleware edit with read, edit, and test tool cards">
    <img class="light:sl-hidden" src="/rho/assets/rho-ui-demo.svg" width="1008" height="848" alt="Rho terminal UI showing a request-ID middleware edit with read, edit, and test tool cards">
  </a>
  <figcaption>Interactive TUI</figcaption>
</figure>

## Guides

- [Install and first run](/getting-started) - Getting started → install → auth → model
- [Terminal UI](/interactive-tui) - Interactive TUI, inline shell, sessions
- [Automation and CI](/automation-cli) - rho run, workflows, scripting
- [Configure and extend](/configuration) - Config, tools, skills, hooks, subagents, plugins
- [Embed in Rust](/sdk/) - rho-sdk providers, tools, sessions, events
- [Contribute](/development) - Development guide and changelogs

Rho comes with the developer tools you already use. [Herdr](/integrations/herdr) and [RTK](/integrations/rtk) need no extra configuration. [Providers](/providers/) and [authentication](/authentication-and-models) cover model setup. Source on [GitHub](https://github.com/matthewyjiang/rho).
