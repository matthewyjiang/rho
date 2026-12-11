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

A [daemon frontend](/protocol#session-runtimes) can check before opening a session. With `probe_sign_in: true`, `rho/runtime/list` returns the last `signed_out` reason and starts a background `devin auth status` when due. This costs no cloud session. A signed-out Devin is not `unavailable`: the session still opens.

Repeat the request to see a fresh result. The daemon checks at most once per second per cached sign-in (the executable, `HOME` and `XDG_DATA_HOME`), never twice at once. It keeps up to four sign-ins and skips new checks while all four are busy. After ten seconds a hint expires. The first turn checks again even if the list had no hint.

## What a run needs

- **Bypass only.** Devin runs every tool on its own VM and asks no permission, so a Devin agent or session runs only in Bypass; any other mode is refused. Rho serves it none of its tools, and a definition takes no `tools:` list.
- **A pushed branch.** Devin's VM sees only what your workspace has pushed, so a run starts only on a clean checkout of a branch whose commit is on a remote branch Devin can fetch. Otherwise it fails before Devin starts and says what to push.
- **Models.** `model:` sets the session's `devin_version` option. Omit it to run Devin's own default. Optional `options:` sets Devin's other session options, such as `platform: macos` ([runtime options](/subagents/definition-schema#runtime-options)). See [Models](#models).
- **Your repository.** A new Devin session opens on the repository your branch is pushed to, which Devin's `repos` option names `owner/name` (for `github.com/owner/name`). Rho reads the repositories Devin lists, 100 at a time, until it finds it. If your Devin organization doesn't list it, the run fails before its prompt, so it costs no quota:

  ```text
  devin can't reach github.com/owner/name: organization "Personal" doesn't list it (it lists: owner/other, …); connect it in Devin, or set the repos option to "" to run without one
  ```

  Connect the repository in Devin's integrations, or set `repos: ""` in the definition's `options:` (or the session's runtime options) to run without one. A `repos` you set always wins, any repository Devin lists included. A workspace in no git repository opens on none, as does any session when Devin offers no `repos` option. Devin names a repository without its host, so on a forge other than GitHub, a GitHub repository of the same `owner/name` that your organization also connects matches too.
- **Options.** Of Devin's session options, a client such as rho-ui offers only `platform` (Linux, macOS or Windows VM) as a choice. Organization (`org_id`) and Persona (`persona_slug`) stay at Devin's defaults unless a definition's `options:` or a session's runtime options set them; in two organizations, set `org_id` to the one that lists your repository.

A daemon session picks Devin by `runtime: devin` in [`rho/session/new`](/protocol#session-runtimes) or the `sessions` tool's `new`; see [daemon sessions](/daemon#external-agent-sessions) for how its turns run. A session on Rho's own loop can also hand its conversation off to Devin in place, by a `model` change to one of Devin's models, as it can to Claude Code or Antigravity ([context handoffs](/protocol#context-handoffs)). Only a session in Bypass can, since Devin runs in no stricter mode, and a switch from any other mode is refused with `PermissionModeUnsupported`. Its first Devin turn, which carries the summary Rho's model wrote, still starts only once its branch is pushed.

## Models

Devin names its models only in a cloud session's `devin_version` option, so Rho offers the values Devin's last new session offered, under the names Devin gives them, and keeps no list of its own. A cloud session opened by hand on Devin CLI 3000.16.16 with a Pro login (2026-12-08) offered these, on `devin-2-5` until one was set:

| Values | What Devin said of them |
| --- | --- |
| `devin-auto`, `devin-ultra`, `devin-fast-ultra`, `devin-2-5`, `devin-fast-opus`, `devin-gemini-4-neon` | no description recorded |
| `devin_lite` | "Lite: Tuned for smaller, well-defined tasks. 30-40% cheaper" |
| `devin-swe21-low`, `-medium`, `-high`, `-xhigh`, `-max` | SWE-2.1, "Cognition's latest model. Preview available until Jan 4" |
| `devin-swe21-lightning-low` through `-max` | no description recorded; the local CLI's `devin models` lists Lightning as paid |

The SWE-2.1 values without `lightning` are a preview Devin offers until Jan 4, 2027, as it described them on 2026-12-08, and Devin may drop any value at any time. A run on a value Devin no longer offers fails before its prompt, naming the option, the value, and the values Devin offers now:

```text
acp: session/set_config_option `devin_version`: value `devin-swe21-low` is not advertised (available: devin-auto, devin-ultra, …)
```

The same holds for `platform` and Devin's other options. Pick another value, or omit `model:` to run Devin's default.

## Free mode

Devin's Free models apply only to the Devin CLI's and Devin Desktop's local agent ("using a model that is free for your plan does not count against your quota", in [Devin's quota docs](https://docs.devin.ai/desktop/accounts/quota.md#free-models)). A Rho run is a cloud session through the ACP relay, so those offers don't apply to it. Devin's Free mode for cloud sessions, `devin-free-for-teams`, is only for sessions a person starts from the webapp, Slack, Teams, Desktop or the mobile apps: an ACP session does not offer it, so Rho refuses `model: devin-free-for-teams` before the prompt, as it refuses any value Devin does not offer (see [Models](#models)). Devin itself refuses an ACP session set to it anyway, at its first prompt, and runs and bills nothing.

## Quota

Every Rho run on Devin is a billed cloud session on your plan's quota, whichever model it runs. In the sessions recorded for this release, Devin's relay reported no usage or cost, so a Devin run's result carries none unless Devin starts reporting it, and `/limits` has no Devin row. Check your usage in the Devin webapp, or with the Devin CLI's own `/usage` command, in its interactive session (Rho's `/usage` is its `/limits`).

Devin bills the session's work and the VM time it keeps (["Virtual machine time (typically a small fraction of total usage)"](https://docs.devin.ai/admin/billing/usage.md)). A 20-second macOS session that ran one command (2026-12-08, `devin-swe21-medium`, Pro) moved neither the daily nor the weekly bar, which Devin's `/usage` shows in whole percent. A turn can run quietly for many minutes while Devin waits on a long command on its VM, and that VM time counts.

## Cancel and questions

- **Cancel ends the turn, not its commands.** Devin's `session/cancel` stops the turn at once, but what the turn started on its VM keeps running: a `sleep 600` was still running 76 seconds after the cancel. So Rho then sends Devin one more prompt, asking it to stop every command and process the cancelled turn started and to start nothing new. The run ends once Devin took that prompt, refused it or closed the connection, or after 3 seconds, and says what happened. Devin runs that cleanup turn on its own, and it draws on your quota like any turn.
- **Questions come after the turn.** Devin asks you a question as its turn ends: the turn goes idle, then the question arrives, and your answer starts a turn of Devin's own. Rho keeps the turn open for it, as long as the question is with you, and otherwise for up to 10 seconds after the turn went idle or you last answered; the turn your answer starts belongs to the same Rho turn. A run nobody attends answers the question cancelled.
- **No permission requests.** Devin asks no permission before running a tool, which is why a Devin agent or session runs only in Bypass. Devin may say it wants access to your machine ("Local Hands"); that is a display only, nothing can approve it, and each prompt tells Devin to run everything on its own VM instead.
