---
title: MCP server
---

`rho mcp serve` turns Rho into a [Model Context Protocol](https://modelcontextprotocol.io/) server. Another agent, such as Claude Code, Codex, or a Rho session, can then start Rho sessions in any workspace, follow their turns, and read their answers. The sessions run in the [daemon](/daemon), which the server starts if needed. The server is a thin front: every call it takes, the daemon runs, through the same session control its sessions' `sessions` tool uses. With a daemon too old for that, every call fails until the daemon switches to the new version ([Updates](#http-updates)).

The server speaks stdio by default. For hosts that connect by URL, use [`--http`](#over-http). A Rho agent gets the same tools through its [`sessions` tool](/sessions#starting-and-driving-other-sessions).

## Tools

| Tool | What it does | Access |
| --- | --- | --- |
| `list` | Lists sessions with their id, workspace, state, who opened them, title, parent session, and how many things on their surfaces wait for the person (`waiting`). Filter by `workspace`, `state`, or `opened_by`; `hide_idle` leaves out sessions in state `idle`. See [Sessions you opened yourself](#sessions-you-opened-yourself). | read |
| `read` | Returns a session's transcript as text, a page at a time, from character `start` or from the message whose id is, or ends in, `from`. For a [bot's](/bot) session it has what the bot sent, but not over HTTP. | read |
| `new` | Starts a session in `workspace` (an absolute path) with a first `prompt`. Optional `agent` and `model`, or `runtime` (`claude-cli`, `antigravity`, `devin`, or `kiro`) to run it on that runtime's own agent and model, with `options` setting that agent's own [session options](/protocol#runtime-options), such as `{"platform": "macos"}` for Devin. `claude-cli` also runs an `agent` of rho's that can run there, such as `lead` ([which can](/protocol#session-runtimes)). `worktree: true` runs it in a new [git worktree](/daemon#sessions-in-worktrees). In a folder that is no repository but holds several, `worktree` lists the ones to add a worktree of, such as `["api", "src/web"]`. The agent `lead` needs no `workspace`: Rho makes it [a folder of its own](/sessions#starting-a-lead), which a token must reach. It also takes `projects`, the folders it may work in. | write |
| `prompt` | Returns `turn: queued` when the daemon accepts the message, not when a turn reads it. A prompt to a linked machine still waits for the turn to start or joins a running turn, and returns `queued` only when the agent there can't take a message mid-turn. Older daemons return `started` or `joined`. At the session limit, a message can still join a running turn. See [Prompting a busy session](/sessions#prompting-a-busy-session). | write |
| `steer` | Sends `prompt` to the running turn only, and fails when none takes it. | write |
| `cancel` | Stops the turn in progress. | write |
| `wait` | Waits for the turn to end or ask for input. See [Following a turn](#following-a-turn). | read |
| `answer` | Answers a question the session waits on, by its `request` id from `wait`'s `inputs`, with `answers` or `decline`. Never an approval. See [Answering a session's questions](#answering-questions). | write |
| `watch` | HTTP only. POSTs the session's news to a [webhook](#webhooks) until it settles. Returns where the session is now, as `wait` does. | read |
| `unwatch` | HTTP only. Stops watching the session. | read |

`prompt` and `steer` still accept `text`, the name earlier releases gave their message, as a deprecated alias of `prompt`.

Over HTTP, `new` and `prompt` also take `notify`, a [webhook](#webhooks) name, to watch the session from that turn on.

`new` and `list` take `machine`, and the other tools a `<machine>:<id>` session, to reach a machine [linked](/mesh) with this one, as a Rho agent's [`sessions` tool](/sessions#sessions-on-another-machine) does. See [Linked machines](#linked-machines).

A server with [remotes](#remotes), which are deprecated, also takes `server` on every tool: the machine to act on.

Over stdio the host has write access unless you start the server [read-only](#read-only-over-stdio). Over HTTP each [token](#tokens) has read or write access.

## Following a turn

`new` returns once the first turn starts. A local `prompt` returns once the daemon saves the message. `wait` follows the session, and returns when it settles, with no turn running and none rho will start for its background work, when it needs a person, or after `timeout_secs` (30 by default, at most 50). A session the TUI opened ends its turn while a subagent runs and starts a turn of its own to deliver the result; `wait` returns that turn's outcome:

```json
{
  "session": "8c1e…",
  "state": "completed",
  "done": true,
  "outcome": {"type": "answered", "text": "…", "stop": "end_turn"},
  "cursor": "4f0a…:42",
  "title": "Fix the flaky test"
}
```

- If `done` is false, a turn is still running, or the last one ended but background work is still due, such as a subagent or task whose result rho will deliver in a turn of its own. Call `wait` again with the returned `cursor`.
- `outcome` is how the last turn ended, present once it ended even while `done` is false. It is final once `done` is true; until then a later turn, such as the one that delivers a result, may replace it.
- `outcome.text` is the final answer. `read` returns the whole conversation.
- `inputs` lists the approvals or questions the turn waits on, each with its `id`. `answer` answers a question ([Answering a session's questions](#answering-questions)). A subagent's question stops `wait` too, even with no turn running.
- `turn` is the turn `state` is of.
- `queue` is where a `queued` turn stands in line for the daemon's agent budget: the `budget`, its `limit`, and its `position`, 1 for the next to start. `list` gives it too.
- `title` is the session's title, as `list` gives it, once it has one. `read`, `prompt`, `steer`, `cancel`, and `answer` return it too, beside the `session` they acted on.

## Sessions you opened yourself

The tools reach every session the [daemon](/daemon) knows, not only the ones a caller started through this server. A session you opened in the TUI, a web UI, or with `rho run --detach` can be listed, read, followed, steered, prompted, and cancelled like any other. Over HTTP, a token reaches a session by its workspace, whoever opened it: see [Tokens](#tokens).

Each `list` entry says who opened the session:

```json
{"sessions": [
  {"session": "8c1e…", "workspace": "/home/me/src/app", "state": "running", "opened_by": "person", "title": "Fix the flaky test", "updated_at": 1795516591},
  {"session": "4f0a…", "workspace": "/home/me/src/app", "state": "completed", "opened_by": "agent", "updated_at": 1795510211}
], "more": false}
```

- `opened_by` is `agent` for a session opened through this server or a Rho agent's [`sessions` tool](/sessions#starting-and-driving-other-sessions), and `person` for any other, such as one you opened in the TUI. It does not name the token or the frontend: the daemon does not record them. A session that an agent in one of your own sessions starts from its shell with `rho run --detach` also lists as `person`.
- `title` is the session's title, once it has one. Rho names a session during its first turn, and you can rename it. Once the daemon unloads a session, its title comes from the saved session, so a fork, and a session whose workspace directory is gone, then list without one.
- `opened_by: "person"` as an argument lists only those sessions. `hide_idle: true` leaves out sessions in state `idle`, which the daemon has run no turn on: one opened and not yet prompted, or an older saved session you reopened and have not prompted since.

`list` returns 20 sessions unless `limit` asks for more, so filter rather than page through a busy machine.

A turn the caller starts on your session runs with the caller's [scope](#scope-follows-the-sessions-a-token-starts). Your next prompt from the TUI runs with your own again. A frontend that follows the session gets the caller's turns as they happen.

- A running turn can read a queued `prompt` with your scope if you started the turn. If the turn finishes without reading it, it waits for another turn. After a failure, stop or crash, Rho holds saved, unread messages instead of running them automatically. A busy session refuses commands such as `/compact`.
- A turn the caller starts runs its commands with the environment of the `rho mcp serve` process, its `PATH` included, not your shell's.
- If you opened the session with `RHO_TRUST_PROJECT_*` variables the server was started without, or the other way round, `prompt` is refused and the error names the variables. `RHO_TRUST_PROJECT_HOOKS` counts only when the server was started with it.

## Answering a session's questions {#answering-questions}

When a turn asks a question, such as a `questionnaire`, `wait` returns with `done: true`, `state: "waiting_for_input"`, and the question in `inputs`:

```json
{"session": "8c1e…", "state": "waiting_for_input", "done": true, "inputs": [
  {"id": 3, "ask": {"kind": "question", "title": "questionnaire", "questions": [
    {"id": "height", "prompt": "Work surface: one row height", "choices": [
      {"value": "Compact", "label": "Compact"}, {"value": "Comfortable", "label": "Comfortable"}
    ], "selection": "one", "allow_other": true, "required": true}
  ]}}
]}
```

`answer` answers it with the request's `id` as `request`, and `answers` keyed by question `id`:

```json
{"session": "8c1e…", "request": 3, "answers": {"height": ["Comfortable"]}}
```

- Name a choice by its `label` or its `value`. A question whose `selection` is `one` takes one; `many` takes several. Where `allow_other` is true, an answer may be your own text instead.
- `decline: true` in place of `answers` declines the questions.
- Answers that don't fit the questions, such as an unknown question id or text a question without `allow_other` does not take, are refused with the questions or choices it does take, and the question stays open.
- The first answer wins, whether a person's in the TUI, yours, or a timeout's. A request already answered, timed out, or withdrawn is refused as not open. Call `wait` again to see what is open now.
- The session's turn goes on as soon as the answer is in, and the next `wait` follows it. The asking tool sees the answers marked as an agent's, not the user's: a questionnaire's saved result records `"source": "agent"`, attached frontends show that an agent outside Rho answered, and the [auto mode](/configuration/permissions) classifier never counts it as your consent.

Answering needs `write` access to the session's workspace, as `prompt` and `steer` do, so a token reaches the questions of every session it may prompt, including ones you opened yourself ([Sessions you opened yourself](#sessions-you-opened-yourself)). A Rho agent should answer with its [`sessions` tool](/sessions#starting-and-driving-other-sessions)'s `answer`, which reaches only the sessions it started. Over this server, a caller whose context says it runs in a session another session started (depth 1 or more) is refused. A session you opened yourself runs at depth 0 and sends no context, so it answers here as any outside agent does, as it can already prompt and steer here. Like the [limits](#limits), the depth is the caller's own word, not a sandbox.

A machine whose Rho predates `answer` refuses it: a hub's remote answers that it has no such tool, and an older daemon behind a newer server says to upgrade. Upgrade Rho on that machine and restart its daemon.

`list` shows a session waiting on you as `state: "waiting_for_input"`. To read what it asks without waiting, call `wait` with `timeout_secs: 0`.

## Approvals stay with people

No tool here answers a session's approvals, plan approvals, secret requests, or an MCP server's request for input (an elicitation): `answer` refuses them, and the daemon refuses any agent's answer to them. An elicitation lists in `inputs` as a `question` like any other; `answer` says that only a person may answer it, and it stays open. When a turn asks for one, `wait` returns with `done: true`, `state: "waiting_for_input"`, and the request in `inputs`. A person answers it from `rho attach <session>` or the TUI, and the next `wait` follows the turn from there.

To let a session work unattended, give it a [permission mode](/configuration/permissions) that does not ask, as you would for `rho run`.

## Limits

Sessions can start sessions, so the server checks two budgets: the depth on every `new`, and concurrent sessions on every `new` and `prompt`:

- Session depth. A session started by a person or an outside agent is depth 1, a session it starts is depth 2, and so on. A session keeps its depth when another session prompts it, so a prompt is never refused for depth. `--max-depth` sets the limit; without it, [`behavior.max_session_depth`](/configuration#behavior) does, 10 by default.
- Concurrent sessions. Each caller may run `--max-sessions` sessions at once, 10 by default. The daemon counts them: each stdio server is a separate caller, as is each HTTP token, whichever server process its calls came through. A session on a linked machine counts too. A session counts until its turn ends, including time waiting for a person. A daemon session's own `sessions` tool instead lets the turns of the sessions it starts wait `queued` for a slot of [`agent_concurrency`](/configuration#behavior), and refuses only past 512, or never while that is `"unlimited"`.

Over HTTP, each token may also [watch](#webhooks) `--max-watches` sessions at once: unless set, 5 × `--max-sessions` (50 by default). A watch counts until its news is delivered or it is removed, including while it is stopped on an error. `rho mcp webhook list` shows each token's count against the limit.

A request past a budget is refused with the budget, its limit, and the value asked for:

```text
session depth budget: limit 10, asked 11; a session at depth 10 may not start another (the limit is `behavior.max_session_depth` in config.toml, or `rho mcp serve --max-depth`)
concurrent sessions budget for token "ci": limit 10, asked 11
session watches budget for token "ci": limit 50, asked 51
```

These limits stop runaway recursion. They are not a sandbox, since a session with a shell can reach the daemon directly.

## Sessions' environment

Sessions get the server's environment, including its `PATH`, as if you started them from the server's shell. Under a service manager that is the service's environment; see [Running as a service](/daemon#running-as-a-service).

## Registering over stdio

The host starts `rho mcp serve` itself. If the host does not inherit your shell's `PATH`, give it the full path to `rho`.

Claude Code:

```bash
claude mcp add --transport stdio rho -- rho mcp serve
```

Codex, in `~/.codex/config.toml`:

```toml
[mcp_servers.rho]
command = "rho"
args = ["mcp", "serve"]
```

Rho, in `~/.rho/config.toml`, so one Rho session can drive others:

```toml
[mcp.servers.rho]
transport = "stdio"
command = "rho"
args = ["mcp", "serve"]
```

A Rho host starts stdio servers with a [sanitized environment](/integrations/mcp#stdio-servers), and the sessions this server starts inherit it. List any variables their tools need in `env_from_env`.

Add `--max-depth` or `--max-sessions` after `serve` to change the [limits](#limits).

When the host closes stdin, the server answers the calls it has already read, for up to 70 seconds, and exits. If a call is still running then, it exits with an error.

### Read-only over stdio

Add `--scope read` for a host that should watch sessions but never start or change one:

```bash
claude mcp add --transport stdio rho-watch -- rho mcp serve --scope read
```

The write tools are refused:

```text
this server's caller has read access; `new` needs write
```

`--scope write` is the default. `--scope` does not work with `--http`, where each [token](#tokens) carries its own scope.

## Over HTTP

To have the [daemon](/daemon#one-service) serve MCP over HTTP from now on, after reboots too:

```bash
rho mcp setup --http 127.0.0.1:8765
```

Run it again to change the address or an option; what you leave out goes back to its default. `rho mcp remove` stops it. `rho daemon status` shows the address. To run a server in the foreground instead, with the same options:

```bash
rho mcp serve --http 127.0.0.1:8765
```

That is deprecated and will be removed in Rho 4.0. [From separate services](/daemon#from-separate-services) says how to move.

The server prints its URL, `http://127.0.0.1:8765/mcp`, on stderr. Port `0` picks a free port.

It binds a loopback address, or this machine's address on a private network: `10.x`, `172.16–31.x`, `192.168.x`, an overlay network peer's `100.64.0.0/10` address such as NetBird's or Tailscale's, or an IPv6 unique local address. It refuses any other address, including `0.0.0.0`.

```bash
rho mcp serve --http 100.75.19.168:8765   # this machine's NetBird address
```

On a private network address the server speaks plain HTTP, and says so on stderr: anyone who can read traffic on that network can read the requests, bearer tokens included. Use it on a network that encrypts its own traffic, such as NetBird or Tailscale, or one you trust. Requests to the address are accepted as their `Host` without `--allow-host`. To reach the server from anywhere else, use a tunnel such as an SSH forward.

### Updates {#http-updates}

When you update Rho, the HTTP server notices the new executable within a second, as the [daemon](/daemon#upgrading-in-place) does, and switches to it on the same address: on macOS and Linux as the same process, and on Windows as a new process with the same arguments, in the same console (see [the daemon's bridge](/daemon#over-http) for what that means in a terminal or under a service wrapper). First it stops taking new connections and lets the calls under way finish, waiting at most 90 seconds, then cuts the rest short. A host that connects meanwhile waits until the new version answers, except on Windows, where it is refused for that moment and calls again. The hosts' MCP sessions end with the switch, so each host starts a new one, as MCP hosts do for a session the server no longer knows. A host that doesn't, and keeps calling without its session, fails every call with `400 Bad Request: Session ID is required`: reconnect it, which starts a new session. The server logs those requests ([Refused requests](#http-refusals)). Watches carry over, and news that came during the switch is sent; a webhook POST under way at the moment of the switch may be sent twice, as after a crash. If calls still run after 90 seconds, or the new file is not rho, the server says so on stderr. Rolling back to an older version works the same way, except that the server closes its address while it switches and the older version opens it again, so a host that connects in that moment is refused and calls again; on Windows every switch works this way. A server started over stdio keeps running its version until its host starts it again. If you install with mise or Homebrew, the new version lands at a different path, and the server can't see it; restart the service.

The server sends every call through this machine's daemon, and the daemon [switches later](/daemon#upgrading-in-place): only once nothing runs on it. When you update from a Rho older than 3.18, calls fail until it has switched, with "the rho daemon predates this server". While it waits, `rho daemon status` shows `upgrade pending`. Calls work again by themselves once it switches. `rho daemon restart` switches it right away, but interrupts running turns. With mise or Homebrew, the daemon doesn't switch by itself, so restart it once your work is done.

### Tokens

Every HTTP request needs a bearer token. Create one and name the workspaces it may reach:

```bash
rho mcp token rotate laptop --scope write --workspace ~/src/app --workspace ~/src/lib
```

`rotate` prints the secret once on stdout. Rho keeps only a hash of it, in your [credential store](/authentication-and-models#where-credentials-live). Clients send it as `Authorization: Bearer <secret>`.

- `--scope read`, the default, allows `list`, `read`, and `wait`. `--scope write` also allows `new`, `prompt`, `steer`, `cancel`, and `answer`.
- `--workspace` grants a directory and everything under it. A new token needs at least one. The token reaches every session there, [whoever opened it](#sessions-you-opened-yourself), and cannot see or touch sessions anywhere else. `--workspace /` reaches every session on the machine: with `--scope read` to watch them all, with `--scope write` to drive them all and start sessions anywhere. A daemon session in a [worktree](/daemon#sessions-in-worktrees), such as one `new` starts with `worktree: true`, counts as in the workspace it was started in, so a token that reaches that workspace reaches the session too, though its worktree is under `~/.rho/worktrees`. A foreground `rho run --worktree` session counts as in its worktree only.
- `--machine NAME[:PATH]` lets the token reach the [linked machine](#linked-machines) `NAME`, as `rho machines list` names it, or by its daemon id to pin the token to that one machine, in the folder `PATH` on that machine, or in any folder without one. Give `PATH` as that machine writes it (`C:\Users\me\src` for a Windows machine, in quotes in most shells) and resolves it, through any symlinks (`/private/tmp`, not `/tmp`, on macOS): a session there that works outside it, as that machine resolves its folder, is refused. Repeat it for more machines or folders. With no `--machine`, the token reaches this machine's sessions only.
- Running `rotate` on an existing token issues a new secret. It keeps the token's scope, workspaces and machines unless you pass new ones; `--no-machine` takes its machines away.

```bash
rho mcp token list           # names, scopes, workspaces and machines; --json for JSON
rho mcp token revoke laptop  # reject further requests with this token
```

Rotations and revokes apply from the next request, without a restart. They do not stop work already in progress. A request with a missing or unknown token gets `401 Unauthorized`.

### Token scope {#scope-follows-the-sessions-a-token-starts}

A turn that a token starts or prompts runs with the token's scope and workspaces. Any `rho mcp serve` the session calls holds it to that scope too. A session the token started keeps that limit for good, so a person who prompts it later does not give it their own access.

Like the [limits](#limits), this is not a sandbox. A write token can also prompt, steer, cancel, and answer the questions of a session someone else opened in its workspaces, yours included, and a prompt or steer that joins a running turn is read with the scope of whoever started it. To keep a caller off your own sessions, give its token workspaces you do not work in yourself.

### Hosts and origins

The server accepts requests whose `Host` is `localhost`, `127.0.0.1`, or `::1`. Behind a tunnel that keeps the public hostname, allow that name:

```bash
rho mcp serve --http 127.0.0.1:8765 --allow-host mcp.example.com
```

Requests with an `Origin` header get `403 Forbidden` unless `--allow-origin` names the origin, so a web page cannot drive the server. Non-browser MCP hosts send no `Origin`. Both flags can be repeated.

### Refused requests {#http-refusals}

The server says the requests it refuses on stderr, which a service's journal keeps (`journalctl --user -u rho-mcp`): a missing or unknown bearer token, a `Host` or `Origin` it doesn't allow, a request without a session ID, and a session ID it doesn't know. The line names the method, the path, the status and its reason, and, once the token is known, the token's name and the MCP client that used it last:

```text
rho mcp serve: refused POST /mcp: 400 Bad Request: Session ID is required (token grok, last used by mcp-remote 0.18.1)
```

It never names a token's secret, the session ID, or a request's body. A host that is stuck repeats the same refusal with every call, so the first of each token and status is said at once, and the rest within a minute are counted in one line as the minute ends; a count still open when the server stops or updates is lost:

```text
rho mcp serve: refused 49 more requests with 400 in the last 60 s (token grok)
```

A host that still sends its old session ID gets `404 Not Found: Session not found` instead. A JSON-RPC error, such as an unknown tool, is an answer the host reads, and is not said here, nor is the `GET` without a session ID that `mcp-remote` sends before it initializes.

### Connection limits {#http-connection-limits}

At most 256 connections that haven't sent a valid token stay open at once, or fewer where the system allows few open files, and a request without one has 30 seconds to arrive. Past that the server closes connections as [the bridge does](/bridge#connection-limits). A host's connection that sent a valid token doesn't count, however long it is quiet.

### Registering by URL

These examples assume the token's secret is in `RHO_MCP_TOKEN`.

Claude Code:

```bash
claude mcp add --transport http rho https://mcp.example.com/mcp \
  --header "Authorization: Bearer $RHO_MCP_TOKEN"
```

Codex, in `~/.codex/config.toml`:

```toml
[mcp_servers.rho]
url = "https://mcp.example.com/mcp"
bearer_token_env_var = "RHO_MCP_TOKEN"
```

Rho, in `~/.rho/config.toml` (see [Streamable HTTP servers](/integrations/mcp#streamable-http-servers)), with `RHO_MCP_AUTHORIZATION="Bearer <secret>"` in Rho's environment:

```toml
[mcp.servers.rho]
transport = "streamable_http"
url = "https://mcp.example.com/mcp"
headers_from_env = { Authorization = "RHO_MCP_AUTHORIZATION" }
```

### Webhooks

An HTTP server can POST to a webhook when a session has news, so a remote host such as a bot routine does not have to keep calling `wait`. [Grok Bot](/integrations/grok-bot) walks through a full setup. Add a target, bound to the tokens that may use it, with its bearer secret on stdin:

```bash
printf %s "$ROUTINE_KEY" | rho mcp webhook add grok --url https://example.com/hooks/abc --token grok
rho mcp webhook list           # targets, last delivery, stalled and waiting watches, each token's watch count; --json for JSON
rho mcp webhook remove grok
```

- `--url` must be `https`, or `http` to a loopback host, with no user name or password in it.
- `--token` can be repeated. A token can use only the targets bound to it. Running `add` again replaces the target.
- The secret is kept in your [credential store](/authentication-and-models#where-credentials-live). No list, tool result, or log shows it.

Then a caller with a token watches a session with `watch`, or with `notify` on the `new` or `prompt` that starts its turn:

```json
{"workspace": "/home/me/src/app", "prompt": "Fix the flaky test", "notify": "grok"}
```

The server POSTs to the target's URL with `Authorization: Bearer <secret>` and `Content-Type: application/json`. The body is what `wait` would return, plus `server`, the server's `--name`, which defaults to the host name:

```json
{"server": "lab-box", "session": "8c1e…", "state": "completed", "done": true, "turn": "…", "outcome": {"type": "answered", "text": "…", "stop": "end_turn"}, "cursor": "4f0a…:42"}
```

What fires:

- Each time the session stops for a person, with `state: "waiting_for_input"` and the requests in `inputs`.
- Once when the session settles, with no turn running and none rho will start for its background work. That ends the watch. To hear about the next turn, pass `notify` to the `prompt` that starts it.
- If the session already settled when you call `watch`, the answer is the news: it returns `watching: false` and nothing is POSTed. If it is waiting for a person, the answer is that news, and it is not POSTed again.

Once the daemon has accepted `new` or `prompt` with `notify`, the call succeeds even if the watch could not be set up, so a retry never starts the turn twice. Such a result has `watch_error` saying what went wrong; `watch` and `unwatch` report a watch they could not save the same way.

Only watched sessions fire. A turn a person starts from the TUI on a session nobody watches, or whose watch already delivered, sends nothing.

Delivery happens at least once, so the same news can arrive twice. To skip a repeat, compare `turn`, `state`, and the ids in `inputs` with news you already handled: the `waiting_for_input` news and the settle of one turn share its `turn`.

A timeout, a network error, `408`, `429`, or a `5xx` is retried, 2 seconds later, then at gaps doubling up to 10 minutes. That is at most 15 attempts for one piece of news: 10 in the first 17 minutes of gaps, then one every 10 minutes (at most 6 an hour), the last after about 67 minutes of gaps. Those times count the gaps alone: each attempt can also take up to 30 seconds before it times out, so a receiver that never answers is given up on about 75 minutes after the first attempt, plus the server's own checks before each attempt. Any other answer, including a redirect, stops the watch at once. Redirects are never followed. `rho mcp webhook list` shows the last delivery of each target and the error of each watch that stopped. Restarting the server, or watching the session again, retries a stopped watch.

Watches survive a server restart, in `mcp-serve/watches.json` in the rho home (`~/.rho` by default). News that came while the server was down is sent when it starts again; the server starts the rho daemon then if it is not running, so a turn a reboot `interrupted` is reported too. After that, a watch never starts the daemon: if you stop it, the watch stops with an error until the server restarts or the session is watched again. One server per rho home keeps the watches; a second one serves the other tools, does not offer `watch`, `unwatch`, or `notify`, and refuses them.

Security:

- A caller names only a target. Its URL and secret come from `rho mcp webhook add`, so a token holder cannot make the server POST anywhere else.
- Before every POST the server checks again that the token exists, the target is still bound to it, and the session is in the token's workspaces. If not, it drops the watch without POSTing.
- The body carries final answers and approval summaries, including paths and commands, to the target.
- If the target is a paid bot routine, each POST is a billed run, including each approval a person has to answer.

## What the daemon knows about this server

Every `rho mcp serve`, over stdio or HTTP, tells its [daemon](/daemon) it runs, so an app such as rho-ui can show the MCP server on its machine and the clients that use it. The daemon answers with [`rho/mcp/get`](/protocol#this-machine-s-mcp-server), read-only, to clients on its own machine and paired devices, never to linked machines. It shows:

- each server running now: `stdio`, or its HTTP URL, with its process id and when it started. A server that stopped or was killed is not shown;
- each token, with its scope, workspaces and machines, as `rho mcp token list` shows them, when a client last used it, and that client's name and version, as the client gave them when it connected (such as `Claude Desktop 1.2.0`, cut to 128 characters). The client names itself, so treat the name as a label, not proof. Revoking a token forgets its last use;
- each webhook, with its URL's host and its last delivery.

The servers write this in `mcp-serve/` in the rho home (`~/.rho` by default): a file per running server in `servers/`, and each token's last use in `token-uses.json`. A server writes a token's first use since it started at once, then at most once a minute, so a last use can be a minute old, and a server that stops loses at most its last minute of uses. No file holds a secret, and the daemon never returns one: no token secret or hash, and of a webhook's URL only its host, since the rest of a URL, such as a bot routine's, can be a secret.

## Several machines

One `rho mcp serve` drives the sessions of several machines: this machine and every machine linked with it.

[Remotes](#remotes), where the server sends calls on to each other machine's own `rho mcp serve --http`, still work but are deprecated. They go away in the next major release, with the `server` argument. [From remotes to linked machines](#from-remotes-to-linked-machines) moves a setup over one step at a time.

### Linked machines

One `rho mcp serve` reaches every machine its own machine is [linked](/mesh) with, through its daemon: the daemon runs each call ([`rho/session_control/act`](/protocol#a-front-end-s-session-control)) and its links carry it on. Your MCP host needs one connection, and the other machines need no MCP server of their own.

```mermaid
flowchart TD
    H[MCP host] -->|one connection| U[rho mcp serve]
    U --> D[this machine's daemon]
    D -->|link| W[workstation's daemon]
    D -->|link| P[desktop's daemon]
```

Name the machine as `rho machines list` does. `new` and `list` take `machine`, and the session `new` starts there comes back as `<machine>:<id>`, which `read`, `wait`, `prompt`, `steer`, `cancel`, `answer`, `watch` and `unwatch` take. `list` with `"machine": "*"` lists every machine at once, naming each it cannot reach and why. A bare session id is this machine's.

```json
{"machine": "workstation", "workspace": "/home/me/src/app", "prompt": "Run the e2e suite"}
```

A token reaches only the machines you name for it with `--machine` ([Tokens](#tokens)), each in the folders named there:

```bash
rho mcp token rotate grok --scope write --workspace ~/src \
  --machine workstation:/home/me/src --machine desktop
```

A call to a machine the token doesn't name is refused, saying how to name it:

```text
token "grok" reaches no other machine; give it `--machine workstation` (`rho mcp token rotate`)
```

A server over stdio reaches every linked machine, within its own workspaces, as the person on this machine. That person has no session here, so a stdio server lists, reads, waits for and drives sessions there but doesn't start them.

A [watch](#webhooks) follows another machine's session through `wait`, as it does this machine's, and this server POSTs the news to its own webhook, naming this server as `server`. The other machines need no webhook.

#### Who may do what on a linked machine

- A call to another machine acts as **this machine**, via the token: that machine lists a session it starts as "from this machine · the token's name". It never sees the token.
- It's held to the token's access, to its `--machine` folders there, and to what that machine lets this one do ([its grant](/mesh#what-a-linked-machine-may-do-here)): sessions on or off, folders and the highest permission mode. Each limit alone stops a call. A session asking for a mode above the grant's opens at it. A new link lets a linked machine start sessions up to Bypass, in any folder, so a write token that names a machine can start Bypass sessions there unless that machine lowers its grant (`rho machines allow`). That's the reach this machine's own agents have there.
- A session it starts there runs one level deeper and carries this machine as its origin: it and the sessions it starts use sessions on their own machine only. Links never chain, and a call a [hub](#remotes) forwards never takes a link.
- A token's `--workspace` paths are this machine's. They don't limit what it reaches elsewhere; `--machine` does.
- `--machine` names a machine by what this machine calls its link, so a token's reach follows that name: unlink a machine and link another under its name, and the tokens naming it reach the new one. To pin a token to one machine, name its daemon id instead, as `rho machines show NAME` shows it.
- `--max-sessions` counts a token's running sessions on every machine together.
- `answer` answers a question of a session this machine started there, as it does here.

#### When a linked machine can't be reached

- A machine that is asleep, stopped or unreachable fails the call at once with why, as `rho machines list` shows it. Nothing is queued.
- If the link drops while `new` or `prompt` waits on the other machine, whether the session opened or the turn started there is unknown, and the error says so. List that machine's sessions once it's back before trying again. A turn already running there keeps running.
- A watch of a session on a machine that is asleep or unreachable waits for it, without giving up, and `rho mcp webhook list` shows the watch waiting and why. Its webhook hears nothing until the machine answers again.
- A watch of a session on a machine that unlinked this one, or that this one unlinked, ends: the server POSTs `{"session": ..., "detached": "<why>", "server": ...}` to the webhook, and `rho mcp webhook list` shows that the delivery ended the watch.
- If this machine's daemon isn't running, a call starts it. A watch never does: it tries again for an hour, then stops with an error until the server restarts or the session is watched again.
- A token's `new` on a machine whose Rho predates this is refused, saying to update Rho there. `list`, `read` and `wait` still work.

### From remotes to linked machines

A setup where a hub reaches other machines through [remotes](#remotes), each running its own `rho mcp serve --http`, moves to one server over links one step at a time. Every step has a check, and every step can be rolled back while the remotes still work. Below, the hub is the machine your MCP host connects to, and `far` is a machine it reaches as a remote; repeat the far-machine steps for each.

| # | Step | Check | Roll back |
| --- | --- | --- | --- |
| 1 | Update Rho on the hub and on every far machine to this release. | `rho --version` on each | Install the earlier release again. |
| 2 | Link the hub with each far machine ([Linking two machines](/mesh#linking-two-machines)). A far machine needs its daemon's bridge listening ([Both machines listen](/mesh#both-machines-listen)); if its `rho mcp serve --http` holds the port the bridge would take, give the bridge another. | `rho machines list` on both shows the other online. | `rho machines unlink far`, and turn the bridge off again if you turned it on for this. |
| 3 | On each far machine, narrow what the hub may do there to what the remote's token for the hub reached: `rho machines allow hub --folder <the token's workspace>`, and `--up-to` the mode you want. | `rho machines show hub` on the far machine | `rho machines allow hub --any-folder` |
| 4 | On the hub, rotate a new token beside the one your host uses, with the same scope and workspaces and a `--machine far:<folder>` for each far machine. Bind your webhooks to it too: `rho mcp webhook add <name> --url ... --token <old> --token <new>`, the secret on stdin. | With the new token, `list` with `"machine": "*"` lists every machine. | `rho mcp token revoke <new>`; the old token is untouched. |
| 5 | Point your host at the new token, and from `server: "far"` to `machine: "far"`. Watches started with `server` finish on their own; new ones use `machine`. | A `new` with `notify` on each far machine; `rho mcp webhook list` shows the last delivery `200`. | Point the host back at the old token and `server`. |
| 6 | On the hub, `rho mcp remote remove far` for each remote, stop whatever carried the hub's calls to it (an SSH forward, say), and revoke the old token. | Step 5's check still passes; `rho mcp remote list` is empty. | Start the forward again and add the remote back ([Adding a remote](#adding-a-remote)), which needs step 7 undone. |
| 7 | On each far machine, stop its `rho mcp serve --http` service and `rho mcp token revoke hub`. | The service is inactive; step 5's check still passes. | Start the service again and add the remote back as in step 6. |

Things that change:

- A token's `--workspace` stays the hub's paths. What it reached on a far machine through that machine's token for the hub, it now reaches through `--machine far:<folder>`, and the far machine's grant to the hub limits it again.
- Webhooks POST from the hub only. A webhook set up on a far machine's own server must be added on the hub.
- `--max-sessions` counts a token's sessions on every machine together, not per remote. Raise it on the hub if your host runs more at once.
- Calls to a far machine depend on the hub's daemon and the link instead of on that machine's MCP server.
- A host that runs `rho mcp serve` over stdio on a far machine isn't affected.
- A link is one connection, which either machine dials, so it works when only one of the two can reach the other. It dials the address the other machine's bridge reports, so an SSH forward doesn't carry it.

### Remotes (deprecated) {#remotes}

Remotes are deprecated: [link the machines](#linked-machines) instead ([From remotes to linked machines](#from-remotes-to-linked-machines)). Until the next major release they work as before. `rho mcp remote` says so on stderr each time it runs, and `rho mcp serve` once as it starts when it has remotes. A call with `server` works unchanged, and its result says nothing of it.

With remotes, one `rho mcp serve` drives the sessions of several machines as a hub. Add each other machine's [HTTP server](#over-http) as a remote, and every tool takes `server`, the machine to act on.

```mermaid
flowchart TD
    H[MCP host] -->|one connection| U[rho mcp serve on the hub]
    U -->|server: hub| D[the hub's daemon]
    U -->|server: lab-box| L[rho mcp serve --http on lab-box]
    U -->|server: laptop| P[rho mcp serve --http on laptop]
```

#### Adding a remote

On the remote, have Rho serve MCP on an address the hub can reach, such as its NetBird address, with `rho mcp setup --http 100.92.10.4:8765 --name lab-box`. Then, from the hub, give the hub a token on the remote and add it, in one line over SSH:

```bash
ssh lab-box '~/.local/bin/rho mcp token rotate hub --scope write --workspace ~/src' \
  | rho mcp remote add lab-box --url http://100.92.10.4:8765/mcp
```

Give the full path of `rho` on the remote: a non-interactive SSH shell often lacks `~/.local/bin` or mise's shims on its `PATH`. If the rotate fails, `add` refuses the empty stdin, so the line fails.

`rho mcp remote add` reads the token's secret on stdin, so it goes from one machine's credential store to the other's without reaching your terminal or shell history. It checks the remote answers with that secret, then saves it in the hub's [credential store](/authentication-and-models#where-credentials-live). If the remote does not answer, nothing is saved, and the error lists the likely causes. Run the line again once it does: the secret the failed line rotated was not saved on the hub, and rotating again replaces it. Until then, a remote already saved under that name is refused, since the rotate replaced its secret. `curl -sS --noproxy '*' -o /dev/null -w '%{http_code}\n' http://100.92.10.4:8765/mcp` from the hub printing `401` shows the remote is reachable. [Grok Bot](/integrations/grok-bot#let-the-hub-reach-it) covers the firewall rule and an SSH-forward fallback. Running `add` again for a name replaces it.

- `--url` must be `https`, or plain `http` to a loopback or private network address, as the remote listens on. A host name for plain `http` must resolve only to private addresses; it is resolved and checked again before every call, and the call connects only to the addresses checked. Plain `http` never goes through a proxy.
- The name is what `server` takes and what [webhook](#webhooks) news calls the machine. Give the remote the same `--name`, so its own logs agree.

```bash
rho mcp remote list           # names and URLs; --json for JSON
rho mcp remote remove lab-box
```

Adding and removing apply from the next call, without a restart. A host sees the new choice of `server` when it next lists the tools.

#### Calling a hub

Once the hub has a remote, every tool takes `server`, one of the hub's own name (its `--name`, the host name by default) and its remotes' names. Every tool but `list` and `unwatch` needs it:

```json
{"server": "lab-box", "workspace": "/home/me/src/app", "prompt": "Fix the flaky test"}
```

```text
`new` needs `server`, the machine to act on: one of hub, lab-box, laptop
```

Results name the machine they came from as `server`. `list` without `server` lists every machine at once, each with its sessions or why it could not list them:

```json
{"servers": [
  {"server": "hub", "sessions": [], "more": false},
  {"server": "lab-box", "sessions": [{"session": "8c1e…", "state": "running", "…": "…"}], "more": false},
  {"server": "laptop", "error": "could not reach server \"laptop\": …"}
]}
```

A hub with no remotes offers no `server` and works as before. If the hub cannot read its remotes from the credential store, it serves its own sessions, and a call naming a remote says why it cannot reach it.

A remote can be a hub too, and two hubs can list each other. A call a hub forwards is served on the sessions of the machine it reaches and goes no further, never over that machine's links.

A machine you can [link](#linked-machines) needs no remote. A call naming both `server` and a linked machine, by `machine` or a `<machine>:<id>` session, is refused: name the machine one way.

#### Who may do what on a remote

- The hub checks the caller's access, read or write, and sends the call on. The remote's token for the hub holds it to that machine's workspaces and [limits](#limits).
- The remote's token for the hub also decides which of that machine's sessions the hub's callers find: every session in its workspaces, [whoever opened it](#sessions-you-opened-yourself). `list`'s filters are passed on to each remote; a remote running an older Rho refuses a filter it does not know, and `list` reports that as the remote's `error`.
- Every token of the hub reaches every remote. A token's `--workspace` paths are on the hub's machine; on a remote, the remote's token for the hub decides which workspaces the call reaches. So a hub token limited to one workspace still reaches every workspace the remotes' tokens allow, and so do the sessions it starts. Keep the remotes' tokens for the hub narrow.
- Session depth counts across machines: a session one hub session starts on a remote runs one level deeper.

Revoke the remote's token (`rho mcp token revoke hub` on the remote) to cut the hub off.

#### Webhooks from a hub

An HTTP hub [watches](#webhooks) remote sessions itself. A `notify` or `watch` with `server` set follows the session through the remote's `wait`, and the hub POSTs its news to its own webhook, naming the remote as `server`. The remotes need no webhook of their own.

Each check reads the remote as the hub has it then, so running `rho mcp remote add` again with a new token or address applies to the watches already running. If a remote stops answering, refuses the hub's secret, or answers with an error that may pass, as with its daemon stopped, the hub tries again at gaps doubling from 2 seconds to a minute, for an hour, so a remote that reboots is followed again once it is back. After that hour the watch stops with an error until the hub restarts or the session is watched again; it still counts toward `--max-watches` until then. A watch's checks never start a remote's daemon: if you stop it, the watch waits for it, as a watch of the hub's own sessions does. A session waiting for a person is checked every 10 seconds until a person answers it. If the remote refuses the session for good, as one it does not know, or is removed from the hub, the watch is dropped.
