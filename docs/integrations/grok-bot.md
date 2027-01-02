---
title: Grok Bot
---

Parent: [Integrations](/integrations).

[Grok Bot](https://docs.x.ai/grok-bot/overview) can run Rho coding agents on your machines and hear back when they finish. It connects to the [MCP server](/mcp-server) of one machine, the main machine here, which also reaches every machine [linked](/mesh) with it. When a session the Bot watches settles or needs you, on any of them, the main machine sends a [webhook](/mcp-server#webhooks) to one of the Bot's routines. The Bot reads the result, then prompts again or tells you.

```mermaid
sequenceDiagram
    participant B as Grok Bot
    participant H as Rho on the main machine
    participant L as Rho on lab-box
    B->>H: new {machine: "lab-box", workspace, prompt, notify: "grok"}
    H->>L: start the session, over the link
    L->>H: the session settled
    H->>B: POST the routine's webhook, session: "lab-box:<id>"
    B->>H: prompt {session: "lab-box:<id>", prompt, notify: "grok"}
```

Grok Bot runs in the cloud, so the main machine needs an HTTPS URL the Bot can reach, unless the Bot's computer is on your private network ([Without a public URL](#private-hub)). The other machines need no MCP server and no public URL. Every webhook delivery is a billed routine run.

## On your machines

### 1. Link the other machines

Skip this if you use one machine. On the main machine, link each of the others:

```bash
rho machines link lab-box
```

[Linking two machines](/mesh#linking-two-machines) says what each needs, and what to do without ssh. On each linked machine you choose what the main machine may do there, such as the folders and the highest permission mode ([`rho machines allow`](/mesh#what-a-linked-machine-may-do-here)).

### 2. Have Rho serve MCP {#hub-service}

On the main machine, allow the public hostname of your tunnel:

```bash
rho mcp setup --http 127.0.0.1:8765 --allow-host main.tail1234.ts.net
```

The daemon serves MCP from then on, after reboots too. Run it from a shell whose `PATH` has the tools your sessions need. If an MCP service you saved earlier still runs, [remove it first](/daemon#from-separate-services).

### 3. Give it an HTTPS URL

The server listens only on loopback. Put a tunnel in front of it that gives a public HTTPS URL, such as a [Cloudflare Tunnel](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/) or [Tailscale Funnel](https://tailscale.com/kb/1223/funnel). With Funnel:

```bash
tailscale funnel --bg 8765
```

The server's bearer tokens are the only gate. Don't put an OAuth proxy such as Cloudflare Access in front of it. Grok Bot's custom connectors send static headers, and its OAuth flow fails against several proxies.

### 4. Create a token for the Bot

```bash
rho mcp token rotate grok --scope write --workspace ~/src/app \
  --machine lab-box:/home/me/src
```

`--workspace` limits the Bot on the main machine. `--machine` names a linked machine it may reach, and the folder there; repeat it for each. Keep the printed secret for step 5.

The token reaches every session in those folders, including the ones you open yourself in the TUI or a web UI, so the Bot can [pick them up](#pick-up-your-sessions). It reaches none outside them. To let it find and drive every session on the main machine, use `--workspace /`; it can then start sessions anywhere too. Running `rotate` again issues a new secret, so update the connector (step 5) after you change what the token reaches.

A session the Bot starts with `worktree: true` runs in a [worktree](/daemon#sessions-in-worktrees) under `~/.rho/work/worktrees`. It still counts as in the folder it was started in, so the token reaches it.

## In Grok Bot

### 5. Add Rho to Grok Bot

In the Grok Bot desktop app, open **Connect apps**, then **Add a custom connector**:

| Field | Value |
| --- | --- |
| Name | `rho` |
| Type | Remote HTTPS |
| Server URL | `https://main.tail1234.ts.net/mcp` |
| HTTP headers | `Authorization: Bearer <secret from step 4>` |

Type the secret into the form. Don't paste it into a chat, where the Bot would see it.

When Rho restarts or [updates](/mcp-server#http-updates), the Bot's MCP session ends, and its client starts a new one. If the Bot's calls keep failing after a restart, often with `400 Bad Request: Session ID is required`, reconnect the connector. Rho logs each of those requests ([Refused requests](/mcp-server#http-refusals)).

### 6. Create the routine that hears from Rho

Ask the Bot:

```text
Create a routine called "Rho session updates" with a webhook trigger.
Instruction: follow the Rho orchestration skill on the JSON body.
```

Open the routine on desktop. Its **Webhook** section shows **POST to** and **key**.

### 7. Point Rho at the routine

On the main machine, save the routine as a webhook target and bind it to the token from step 4:

```bash
read -rs ROUTINE_KEY   # paste the key; it isn't echoed or saved in shell history
printf %s "$ROUTINE_KEY" | rho mcp webhook add grok --url '<POST to URL>' --token grok
unset ROUTINE_KEY
```

The key is read from stdin and kept in your [credential store](/authentication-and-models#where-credentials-live). `rho mcp webhook list` shows the target's last delivery and any error. The linked machines need no webhook.

### 8. Teach the Bot the loop

Ask the Bot to save the prompt below as a skill called "Rho orchestration". Replace the machines and folders with your own, naming each linked machine as `rho machines list` does. [Following a turn](/mcp-server#following-a-turn) describes `inputs` and the rest of the body, and [Webhooks](/mcp-server#webhooks) describes `watch_error`.

````text
You orchestrate Rho coding agents on my machines through the rho connector.
- the main machine, which needs no `machine`: workspaces /home/me/src/app
- lab-box: workspaces /home/me/src
- laptop: workspaces /Users/me/src/lib
`new` and `list` take `machine`. A session on another machine has an id such
as `lab-box:<id>`. Always pass a session id to the other tools exactly as you
got it, with the machine in front.

Starting work
- Call `new` with `workspace` (an absolute path from the list above),
  `prompt`, `notify: "grok"`, and `machine` unless it is the main machine.
  Add `worktree: true` when several sessions may work in the same repository.
- Keep a short ledger: session id, goal, status.
- If the result has `watch_error`, the session started but its webhook may
  never fire. Tell me, and follow that session with `wait` until it is done.
- Do not call `wait` in a loop. The routine "Rho session updates" runs when a
  session you started settles or needs me.

Picking up a session I started
- When I ask about work I started myself, call `list` with
  `opened_by: "person"`, and with `machine`: the one I named, or "*" for
  every machine. Match what I said against `title` and `workspace`; if
  several fit, ask me which.
- A session can have no `title`. If nothing matches by title, show me the
  candidates by `workspace`, `state`, and session id and ask me which.
- `list` returns 20 sessions unless you ask for more. If the answer says
  `more: true`, call it again with a larger `limit`, up to 1000, before
  you pick one. If it still says `more: true`, tell me the list was cut off.
- `unreachable` names the machines that could not answer, and why. Tell me
  before you pick a session: mine may be on one of them.
- Call `read` before you act on it. To follow it, call `watch` with
  `webhook: "grok"`. Add it to the ledger.
- `watch` can answer with the news itself. If it returns `watching: false`,
  the session already settled and no webhook follows: tell me its outcome
  now. If it returns `inputs`, the session is waiting on me and that is not
  sent again: tell me now. If it returns `watch_error`, the watch was not
  saved and the webhook may never fire: tell me, and follow the session
  with `wait` until it is done. Otherwise the webhook brings the news.
- Call `prompt`, `cancel`, or `answer` on it only when I asked for that.

When "Rho session updates" runs, the JSON body has `session`, `turn`,
`state`, `done`, and `outcome` (with the final answer in `outcome.text`) or
`inputs` (the approvals or questions it waits on). `server` is always the
main machine; the session id says where the session runs.
- Deliveries can repeat. If you already handled this session's `turn` in this
  same `state` with the same `inputs`, stop. A turn that asked me something
  and then finished arrives twice, once per state; handle both.
- If it has `detached`, that machine is no longer linked and the watch
  ended. Tell me the reason it gives.
- Check `inputs` first, whatever `state` says. When it is not empty, Rho is
  waiting for me, even with `state: completed` (a delegated agent can ask after
  the turn ended). Tell me the session and what it asks. For a question
  (`ask.kind: "question"`), list each question's `prompt` with its choices'
  labels, and say whether it takes my own words (`allow_other`). Never pick
  an answer yourself.
- When I give you my answer to a question, call `answer` with the `session`,
  `request` (that input's `id`), and `answers` mapping each question's `id`
  to the labels I chose, or to my own words where `allow_other` is true. If I
  say to skip it, pass `decline: true` instead of `answers`. If `answer` says
  the request is not open, someone already answered it: call `wait` with
  `timeout_secs: 0` and tell me where the session is now. If it says the
  answers don't fit, fix them from the choices it names and call it once
  more. If it is refused for another reason, treat it as an approval (next
  rule).
- An approval or a plan approval (`ask.kind` `approval` or `plan_approval`)
  only I can answer, with `rho attach <session>` on that machine. Tell me
  that, and don't prompt that session until it's answered.
- `completed` with no `inputs`: read `outcome.text`. If the goal needs another
  step, call `prompt` with the session, the next instruction as `prompt`, and
  `notify: "grok"`. Otherwise tell me the result in two or three sentences.
- `failed`, `cancelled`, `timed_out`, or `interrupted`: tell me what happened.
  Retry at most once, and only if the cause looks transient.
- Use `read` only when `outcome.text` is not enough to decide.

Boundaries
- Start sessions only in the workspaces listed above.
- Never ask a session to push, merge, deploy, publish, or delete without my OK
  in this chat.
````

## Picking up sessions you started {#pick-up-your-sessions}

The Bot can take over a session you opened yourself, if its folder is one the Bot's token reaches (step 4).

- `list` with `opened_by: "person"` shows your sessions, each with its `workspace`, `state`, and `title`. `hide_idle: true` leaves out the ones in state `idle`, which also hides an older session you reopened and have not prompted since.
- `read` shows what a session did. `watch` with `webhook: "grok"` tells the routine when it settles or needs you; `wait` follows it without a webhook.
- `prompt` queues its next turn or joins the running one, and `cancel` stops it.
- `answer` answers a question it waits on with the choice you told the Bot ([Questions and approvals](#approvals-stay-with-you)).

`person` is every session that was not opened through an MCP server or an agent's `sessions` tool, so one that an agent starts from its shell with `rho run --detach` is listed as `person` too. See [Sessions you opened yourself](/mcp-server#sessions-you-opened-yourself).

## Without a public URL {#private-hub}

If the computer the Bot runs its tools on is on your private network, such as a NetBird peer, it can reach the main machine directly, without a tunnel:

1. In step 2, serve on the machine's private address, without `--allow-host`: `rho mcp setup --http 100.92.10.1:8765`. Skip step 3.
2. Instead of the connector in step 5, ask the Bot to add a custom stdio MCP server that bridges to Rho:

   ```text
   Add a custom MCP server called rho that runs:
   npx -y mcp-remote http://100.92.10.1:8765/mcp --allow-http --transport http-only --header Authorization:${RHO_AUTH}
   ```

   Give it the environment variable `RHO_AUTH` with the value `Bearer <secret from step 4>`. If you give it the value in the chat, the Bot sees the secret, which the connector's form avoids, so keep that token's folders narrow.

Webhooks still work: they need only outbound internet access from the main machine. The other steps stay the same.

Where step 5 says to reconnect, ask the Bot to restart the custom MCP server called rho instead, or to remove it and add it again. After you rotate the token, update `RHO_AUTH` before it restarts.

## Questions and approvals {#approvals-stay-with-you}

A session that asks a question, such as a `questionnaire`, waits, and Rho tells the Bot. The Bot shows you the questions and their choices; when you tell it your pick, it answers with `answer` ([Answering a session's questions](/mcp-server#answering-questions)). The session's turn continues at once. The question records that an agent answered, not you, so [auto mode](/configuration/permissions) never takes it as your consent. On a linked machine, the Bot can answer only for sessions it started there.

Approvals and plan approvals stay with you: no tool answers them. The Bot tells you, and you answer from `rho attach <session>` or the TUI on that machine. To let sessions work without asking, configure a [permission mode](/configuration/permissions) that doesn't ask for those folders, as you would for `rho run`.

## Costs and limits

- Each webhook delivery starts one billed routine run. Grok Bot allows 200 runs an hour per routine and 300 across your routines.
- Only sessions the Bot watches send webhooks: the ones it started or prompted with `notify`, and the ones it called `watch` on. Turns you start yourself on a session nobody watches do not.
- A session sends one webhook when it settles and one each time it asks for input. It doesn't settle while subagents, workflows, or background [tasks](/tools-workspace/background-processes) it waits on still run, so the Bot hears about the end of the work, not each turn.
- The [MCP server's limits](/mcp-server#limits) on session depth, concurrent sessions, and watches apply to the Bot's token, on all machines together.
- While a linked machine is asleep or unreachable, calls to it fail at once and its webhooks wait ([When a linked machine can't be reached](/mcp-server#when-a-linked-machine-can-t-be-reached)).

## Security

- A public URL puts Rho on the internet behind a bearer token that can start agents on every machine the token reaches, and read and drive the sessions you opened yourself there. Keep its folders narrow, and revoke it with `rho mcp token revoke grok` when you stop using it.
- On a linked machine, that machine's grant to the main machine limits the Bot too. `rho machines unlink` cuts it off.
- A write token can answer questions for the sessions it reaches, just as it can prompt them. It never answers an approval, a plan approval, or an MCP server's request for input.
- The Bot only names a webhook target. The URL and key come from `rho mcp webhook add`, so a token holder cannot make it post anywhere else.
- Webhook bodies carry final answers and approval summaries, including paths and commands, to Grok Bot.
