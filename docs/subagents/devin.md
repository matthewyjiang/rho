---
title: Devin Cloud as a runtime (preview)
---

Parent: [Agents and delegation](/subagents).

> **Preview.** Devin is a preview runtime in this release: Rho offers it like any other runtime, but it is not yet proven against live Devin Cloud. Expect rough edges, and check [`/doctor`](#sign-in) before relying on it.

Rho can run an agent on [Devin](https://devin.ai) in Devin Cloud instead of its own loop, in two ways: as a delegated agent that a Rho session starts with its `agent` tool, or as a [daemon session](/daemon#external-agent-sessions) of its own. Either way, Devin runs the turns on its own cloud VM with its own tools, and Rho shows the run, attaches to it, and cancels it. Model choice and runtime choice stay separate: `runtime: devin` is not a Rho provider.

Rho runs `devin acp --cloud`, the Devin CLI's relay to Devin Cloud, and speaks the [Agent Client Protocol](https://agentclientprotocol.com) (ACP) v2 to it over stdio. Each run draws on your Devin plan's quota.

```mermaid
flowchart TD
    parent[Rho parent session] --> agentTool[agent tool]
    client[Rho client or sessions tool] --> session[daemon session, runtime devin]
    agentTool --> relay[devin acp --cloud]
    session --> relay
    relay --> cloud[Devin Cloud VM]
```

## Sign in

1. **Install the Devin CLI** and put `devin` on `PATH`. Rho does not ship or install it.

2. **Sign in** with `/login devin` in Rho, or `rho login devin` in a shell. Either hands the terminal to the CLI's own `devin auth login`, with its pasted-token flow where no browser can open, as over SSH ([Devin runtime sign-in](/authentication-and-models#devin-runtime-sign-in)).

   The sign-in is the Devin CLI's, and `devin acp --cloud` uses it. Rho never stores or reads the token.

3. **Check** with `/doctor` (or `rho doctor`): the `devin (preview)` row under Runtimes shows the CLI's version and whether it is signed in. `/info` shows the same under External runtimes. Both run `devin --version` and `devin auth status`, which start no cloud session.

A run whose `devin` is signed out fails before Devin starts, with ``devin is not signed in: run /login devin, or `rho login devin` in a shell, then try again``. A workflow node, which runs only the `devin` its plan recorded, skips that check and meets the Devin CLI's own error instead.

## What a run needs

- **Bypass only.** Devin runs every tool on its own VM and asks no permission, so a Devin agent or session runs only in Bypass; any other mode is refused. Rho serves it none of its tools, and a definition takes no `tools:` list.
- **A pushed branch.** Devin's VM sees only what your workspace has pushed, so a run starts only on a clean checkout of a branch whose commit is on a remote branch Devin can fetch. Otherwise it fails before Devin starts and says what to push.
- **Models.** `model:` sets the session's `devin_version` option. Omit it to run Devin's own default. Optional `options:` sets Devin's other session options, such as `platform: macos` ([runtime options](/subagents/definition-schema#runtime-options)).

A daemon session picks Devin by `runtime: devin` in [`rho/session/new`](/protocol#session-runtimes) or the `sessions` tool's `new`; see [daemon sessions](/daemon#external-agent-sessions) for how its turns run.
