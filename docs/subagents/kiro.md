---
title: Kiro as a runtime (preview)
---

Parent: [Agents and delegation](/subagents).

> **Preview.** Nobody has checked Plan and Supervised, or anything else here, on real Kiro yet. Rho's side is tested against a scripted stand-in built from Kiro's documentation and other clients' recordings. Expect rough edges.

Rho can run an agent on [Kiro](https://kiro.dev), AWS's coding agent, instead of its own loop, in two ways: as a delegated agent that a Rho session starts with its `agent` tool, or as a [daemon session](/daemon#external-agent-sessions) of its own. Either way, Kiro runs the turns on your machine with its own tools, and Rho shows the run, answers its permission requests, attaches to it, and cancels it. Model choice and runtime choice stay separate: `runtime: kiro` is not a Rho provider.

Rho runs your own `kiro-cli acp` and speaks the [Agent Client Protocol](https://agentclientprotocol.com) (ACP) to it over stdio. That is the only way Rho reaches Kiro, and sessions and subagents that other agents start on Kiro run it too.

```mermaid
flowchart TD
    parent[Rho parent session] --> agentTool[agent tool]
    client[Rho client or sessions tool] --> session[daemon session, runtime kiro]
    agentTool --> kiro[kiro-cli acp]
    session --> kiro
    kiro --> service[Kiro, on your sign-in]
```

While Kiro is a preview, the tools Rho gives an agent don't mention it, so no agent picks it unasked. Ask for it by name, `runtime` `kiro`, and an agent can start a session on it. An agent of yours with `runtime: kiro` is offered like your others.

## Before you use it

Kiro's [FAQ](https://kiro.dev/faq/) says:

> Kiro subscriptions can be used with Kiro IDE, Kiro CLI, Kiro Web, Kiro for iOS and Android apps, Kiro Crew, ACP compatible IDEs, and automation in software development (ex: reviews during CI/CD). Use through third-party automation harnesses (such as OpenClaw) that route requests outside of Kiro's native interfaces is not permitted.

Read it and judge for yourself whether your use fits.

Kiro also has a setting, **Content Collection**, described as "Allow content to be used for service improvement". Rho leaves it as you set it, and refuses it as a session option so that no agent can change it for you. Kiro's [data protection page](https://kiro.dev/docs/privacy-and-security/data-protection) says who it applies to and how to opt out.

## Sign in

1. **Install the [Kiro CLI](https://kiro.dev/docs/cli/)** and put `kiro-cli` on `PATH`. Rho does not ship or install it. Plan and Supervised need 3.9.0 or later.

2. **Sign in** with `/login kiro` in Rho, or `rho login kiro` in a shell. Either hands the terminal to `kiro-cli login`. The sign-in is the Kiro CLI's: Rho never stores or reads the token.

3. **Check** with `/doctor` (or `rho doctor`): the `Kiro (preview)` row under Runtimes shows the CLI's version and whether it is signed in. `/info` shows the same under External runtimes. Both run `kiro-cli --version` and `kiro-cli whoami`, and neither shows your account.

Rho checks no sign-in before a run. If Kiro refuses for want of one, the run fails before its prompt and says to run `kiro-cli login`. When `whoami` answers something Rho doesn't recognize, the sign-in shows as unknown, and runs still start.

## Permission modes

Each run sends Kiro an agent of Rho's, `rho-fenced-agent`, whose tools and permission rules follow the Rho mode. Kiro applies the strictest rule from any scope, deny before ask before allow, so an approval you saved in Kiro doesn't loosen them.

| Rho mode | Kiro's tools | Without asking | Asks you | Refused |
| --- | --- | --- | --- | --- |
| Plan | read, web | read the workspace, use the web | - | file changes, commands, sub-agents, reads outside the workspace, other MCP servers |
| Supervised | all | read the workspace, use the web | file changes, commands, sub-agents, reads outside the workspace, other MCP servers | - |
| Bypass | all | everything | - | - |
| Auto, Allow edits | - | - | - | the run: Rho can't hold Kiro to what these modes approve on their own |

Supervised needs someone to ask, so it runs only in a daemon session a person opened. Rho answers each request once and never picks one of Kiro's "always" options. An approval for the session covers the same thing on the same file, the same command in the same folder, or the same MCP tool, and nothing else: allowing a write to a file doesn't allow deleting it. Sub-agents, and tools Rho doesn't know, ask every time. Rho's own tools follow Rho's policy for the mode.

Before the first prompt, Rho checks that Kiro runs Rho's agent. Kiro accepts an unknown agent and quietly falls back to its default one, so the run fails, with nothing sent to the model, unless Kiro reports Rho's agent as the current one. The run also fails if Kiro leaves that agent later, or if it offers tools that change files or run commands in Plan.

### What Kiro skips in Plan and Supervised

A Kiro hook can approve a tool call before Rho hears of it. So in Plan and Supervised, Rho starts Kiro with `--workspace-trust=untrusted`, where Kiro runs no hooks, neither the workspace's nor your own. Kiro then also leaves out:

- the workspace's steering files, skills, and MCP servers
- the MCP servers you configured in Kiro

Rho sends the project's `AGENTS.md` files and skills itself. A `kiro-cli` older than 3.9.0 refuses the flag, and the run fails and says to update it. Bypass keeps Kiro's default, a trusted workspace, hooks included.

## Models and options

`model:` in a definition, or the model picker in a session, sets Kiro's `model` option. Rho lists the models Kiro offered the last new session, and keeps no list of its own, so the picker has none until a first run. Omit it to run Kiro's own default. Kiro accepts a model it doesn't know, so Rho checks the name against the offered ones and fails the run before its prompt if it isn't there.

`effortLevel`, Kiro's reasoning effort, is the one other [runtime option](/subagents/definition-schema#runtime-options) that Rho lists. Kiro offers it only on a specific model, so pick a model with it. On a model without one, the run goes on without the effort and says so:

```markdown
---
description: Reviews changes on Kiro
runtime: kiro
model: claude-opus-5.6
options:
  effortLevel: high
---
Review the requested changes.
```

Name the file anything but `kiro.md`: the id `kiro` is the built-in session agent's, and Rho skips a definition that takes it.

`mode` and `autopilot` follow the permission mode, so neither can be set as an option.

## Steering

A message you send while a Kiro turn runs goes to Kiro at once, and Kiro reads it between steps. If the turn ends first, Rho takes the message back and sends it as the next turn.

## What is missing

- **Token counts and dollars.** Kiro reports neither, so a Kiro run's usage shows none. Each turn's transcript has a line with the credits and context use Kiro reports instead.
- **MCP arguments in approvals.** Kiro's request names the server and the tool, not what the call passes.
- **Compacting by hand.** Kiro compacts its own conversation. `/compact` is refused. Rho doesn't repeat its instructions right after Kiro compacts: it sends them again with your next prompt to the idle session. A message that was still waiting as a turn ended goes to the same Kiro process, without them.
- **Kiro's own questions.** Rho can't show them, so it answers each as dismissed. In a daemon session, it can ask through Rho's `questionnaire` tool instead.
- **Background commands.** Rho ends Kiro's process with each turn, so it turns Kiro's background jobs off.

## Execution details

Rho runs `kiro-cli acp --agent-engine v3 --auth-method cli` in the workspace, plus `--workspace-trust=untrusted` in Plan and Supervised. It sets `KIRO_TRUST_CLASSIFIER_MODE=off`, so that Kiro's classifier approves nothing for you, and `KIRO_DISABLE_SESSION_TITLE_LLM=true`, so that no credits go to a title nobody sees.

Rho recognizes Kiro's V3 agent by what it advertises over ACP, never by its version. Opening or reopening a session, and each other ACP setup step, may take 90 seconds, longer than other runtimes get, since Kiro may wait on an MCP server's sign-in or fetch something on first use. After that the run fails and names the step.

Each turn of a [daemon session](/daemon#external-agent-sessions) is one run of `kiro-cli acp`. The first starts a Kiro session, and later ones reopen it with `session/load`, after a daemon restart too, sending the agent and its rules again each time. A turn whose Kiro session is gone fails as `conversation_not_restored`.
