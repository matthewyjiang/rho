---
title: Model Context Protocol
---

Rho can connect native agents to ordinary [Model Context Protocol (MCP)](https://modelcontextprotocol.io/) servers. MCP support does not require an Agent Plugin package.

Rho is also an MCP server. `rho mcp serve` lets another agent start, follow, and steer Rho sessions; see [MCP server](/mcp-server).

## Configuration source and precedence

Add servers under `[mcp.servers]` in Rho's config file. Rho reads `~/.rho/config.toml` by default. To keep MCP settings with a project, pass that file with `--config` on a command such as `rho run`:

```bash
rho --config .rho/config.toml run "..."
```

The interactive TUI refuses `--config`, since its session runs in the [daemon](/daemon#daemon-backed-tui) and uses the config in the daemon's Rho home. To use another config there, set `RHO_HOME`.

An explicit `--config` file replaces the default user config. Rho does not merge the two files. The selected file is the only ordinary MCP configuration source for that run. Plugin packages contribute servers separately through [Agent Plugins](/integrations/plugins); they merge with the servers below at session start.

Each table key is the server's stable identity. Identities may contain ASCII letters, digits, `-`, and `_`. Set `enabled = false` to keep an entry without starting it.

When no enabled server exists, Rho does not construct an MCP runtime, spawn a process or task, connect to a URL, run the handshake or `tools/list`, add MCP tools or prompt text, or install MCP shutdown work.

## stdio servers

Rho executes `command` directly and passes `args` as separate arguments. It never invokes a shell. Bare commands use the platform executable search path. Rho skips relative folders in it, such as `.`, so give the full path of a program that is only there.

```toml
[mcp.servers.filesystem]
transport = "stdio"
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/work/project"]
cwd = "/work/project"

[mcp.servers.filesystem.tools]
allow = ["read_file", "list_directory"]
deny = []
```

Rho starts the child with the same sanitized base environment hooks use (paths, home, locale, and on Windows the loader/interpreter variables). It also sets `RHO_HOME` and `XDG_RUNTIME_DIR`, so a [`rho mcp serve`](../mcp-server.md#registering-over-stdio) child reaches the session's daemon. It does not copy credentials or other variables by default. `env` adds literal values. Keep secrets out of the config file with [`env_from_secret`](#stored-secrets), or with `env_from_env`. Its keys are child variable names and its values are ambient variable names:

```toml
[mcp.servers.github]
transport = "stdio"
command = "github-mcp-server"
args = ["stdio"]
env_from_env = { GITHUB_PERSONAL_ACCESS_TOKEN = "GITHUB_TOKEN" }
```

In a [daemon](../daemon.md) session, the ambient environment is that of the client that opened the session. Rho finds `command` on its `PATH` and reads `env_from_env` and `headers_from_env` from it. A running server keeps that environment. [Stored secrets](#stored-secrets) come from the daemon instead, whichever client opened the session. See [Environment](../daemon.md#environment).

The explicit overlay is applied after sanitization, so it may intentionally restore a variable under the name a server expects. **Configuration is the trust boundary:** enabling a server is permission to start it for discovery and to expose its tools. Tool calls are RPCs on that already-running session; they do not re-request process or network capabilities and are not blocked by plan mode. The process is not an operating-system sandbox and runs with the current user's rights.

Rho closes MCP sessions during normal session shutdown. The stdio transport closes the child's input and waits for a clean exit. On Unix, a child still running after 3 seconds gets `SIGTERM` and another 3 seconds before it is killed; on other platforms it is killed after the first wait. Initialization failures also drop and clean up the child.

## Streamable HTTP servers

Use `streamable_http` for current MCP Streamable HTTP. This is not the legacy HTTP+SSE transport. HTTPS is required by default unless `allow_insecure_http` is enabled. Loopback `http://localhost`, `127.0.0.0/8`, and `::1` endpoints are allowed for local development without that flag.

```toml
[mcp.servers.remote]
transport = "streamable_http"
url = "https://mcp.example.com/mcp"
headers_from_env = { Authorization = "MCP_AUTHORIZATION" }
headers = { X-Tenant = "public-tenant" }

[mcp.servers.remote.tools]
deny = ["delete_account"]
```

To reach a cleartext non-loopback host (a LAN IP, an internal hostname), set `allow_insecure_http = true` on that server. Headers and bearer tokens then travel unencrypted. Plugin-provided servers cannot set this flag. OAuth discovery endpoints still require HTTPS or loopback even when the MCP URL is opted in:

```toml
[mcp.servers.lan]
transport = "streamable_http"
url = "http://10.0.0.5:3000/mcp"
allow_insecure_http = true
```

`headers_from_env` maps HTTP header names to ambient variable names. Put the complete header value in the environment, such as `Bearer ...`. Rho does not store it in config or diagnostics. Automatic HTTP redirects are disabled, so configured headers cannot be replayed to another origin.
`headers` supplies literal header values with the configuration. Prefer `headers_from_env` for anything secret. On a name collision, environment-derived headers override literal ones.

As with stdio, configuration is the trust boundary for the remote session; tool calls do not re-request network capability.

## Stored secrets

`env_from_secret` and `headers_from_secret` read secrets Rho stores for the server, instead of variables of your environment. Each lists names, and each name is both the secret's and the child variable's or header's:

```toml
[mcp.servers.exa]
transport = "stdio"
command = "npx"
args = ["-y", "exa-mcp-server"]
env_from_secret = ["EXA_API_KEY"]

[mcp.servers.linear]
transport = "streamable_http"
url = "https://mcp.linear.app/mcp"
headers_from_secret = ["Authorization"]
```

Store each value with `rho mcp secret set`. It reads the value hidden from the terminal, or from standard input when that is not a terminal, so a script can pipe it in:

```bash
rho mcp secret set exa EXA_API_KEY
printf 'Bearer %s' "$LINEAR_TOKEN" | rho mcp secret set linear Authorization
rho mcp secret delete exa EXA_API_KEY   # or: rho mcp secret rm
```

- **Where they live.** In the credential store of the [daemon](../daemon.md), under the server's identity, beside its [OAuth](#oauth) tokens: the store the daemon's config selects, never one a client's `RHO_CREDENTIAL_STORE` names. Secrets live on the machine that runs the server, so they work the same from a remote client or a service, whose environment you cannot easily change.
- **When they apply.** A server reads them each time it connects, so a session opened after you store one uses it, with no daemon restart. A running session picks up a stored or changed secret on [`/mcp reload`](#reloading-servers), which restarts the servers that read it.
- **Copying to another machine.** A client that copies servers between machines can copy their stored secrets with them, sealed so that the client never sees a value ([protocol](/protocol#copying-stored-mcp-secrets)). Undoing the copy restores the server and its secrets together. If you copy a server without its secrets over one of the same name, it reads the values already stored on that machine, so check that its `command` or `url` is one you trust with them.
- **Missing secrets.** A server whose secret holds no value is not started. `/mcp` and `rho mcp list --connect` show it as `needs secret`, naming the secrets to store; `rho mcp list --connect --json` lists them as `missing_secrets`. `rho mcp list --connect` starts the servers itself and reads the store this machine's daemon uses, so run it where the daemon runs; from a remote client, use `/mcp`.
- **One source each.** A name may not also appear in `env` or `env_from_env`, or, for headers, in `headers` or `headers_from_env`. Header names match in any casing, as do variable names on Windows. A server that breaks this rule is reported as invalid and not started; the other servers still load.
- **Asked by the agent.** An agent that configures a server can ask you for its secret itself, with [`request_secret`](/tools-workspace#secrets): you type it into a masked prompt, the session's commands get it as an environment variable the agent never sees, and the agent stores it under the server's secret name by piping that variable to `rho mcp secret set`, as in `printf %s "$EXA_KEY" | rho mcp secret set exa EXA_API_KEY`. The prompt names the variable, not the server, and the server receives the secret wherever its config points: the agent may have written that config, so check the server's `command` or `url` in `[mcp.servers.<id>]` before it reloads. In Auto or Bypass mode no person approves the store in between. In an ACP or `rho run` session, which has no `request_secret`, store the secret with `rho mcp secret set` yourself.
- **Scope.** A server reads only the secrets stored for its own identity. Plugin servers cannot declare either field. Deleting a server from config leaves its secrets stored; remove them with `rho mcp secret delete`.
- **Moving a server.** Secrets belong to a server's name, so if you point it somewhere else by hand, through its `url`, `command`, `args` or environment, the server at the new place receives the old secret. If it should not, first delete that secret with `rho mcp secret delete`, then edit `config.toml`, then store the new secret.

## OAuth

A server that issues its own credentials can be authorized with OAuth 2.1 instead of a header. A server in your config needs nothing for it: when its answer to an unauthenticated request is a 401 that points at OAuth metadata, Rho signs it in with OAuth. An `oauth` table sets the client or the scopes, and makes the server use OAuth even when its 401 says nothing:

```toml
[mcp.servers.remote]
transport = "streamable_http"
url = "https://mcp.example.com/mcp"

[mcp.servers.remote.oauth]
# Both keys are optional. An empty table asks for full discovery.
client_id = "issued-out-of-band"
scopes = ["read", "write"]
```

Leave `client_id` out and Rho registers itself with the authorization server through dynamic client registration (RFC 7591). Leave `scopes` out and Rho asks for the scopes the server's 401 names, or none, leaving the choice to the authorization server. It never asks for every scope the server's metadata lists, which can be far more than you mean to grant; it only adds `offline_access` to the scopes it asks for when the authorization server lists it, so the server issues a refresh token. Nothing secret belongs in this table.

How a server signs in:

1. Rho sends one unauthenticated request and reads the `WWW-Authenticate` header of the 401. That header names the protected resource metadata document (RFC 9728), which names the authorization server, whose metadata (RFC 8414) names the endpoints. A server without an `oauth` table that answers anything but a 401, whose 401 leads to no metadata, or that does not answer within the discovery budget connects as configured, without OAuth.
2. With tokens stored, the server connects with them, refreshing an expired access token without asking. Tokens that no longer refresh count as none.
3. Without them, it needs a sign-in, and does not start. Only a person starts one: Rho registers a client if none is configured, then sends you to the authorization code flow with PKCE (S256) and the `resource` indicator (RFC 8707), so the token is bound to this server.
4. The tokens go into the credential store of the sessions the server runs in, under the server identity: the [daemon](../daemon.md)'s for a daemon session. Later sessions reuse them.

Where you sign in:

- **The TUI.** `/mcp login <server>` starts sign-in through the daemon. The browser must reach a listener on the daemon's machine. Over SSH, open the URL there or run the displayed command on the machine with your browser first. For example, `ssh -N -L "41234:127.0.0.1:41234" HOST` forwards port 41234. Replace `HOST` with your SSH destination and use the port and loopback address shown by Rho. Leave the command running until sign-in finishes. Esc cancels the sign-in, and `/mcp login` is refused during a model turn. The command is the only way the TUI starts a sign-in.
- **A daemon client.** A server that needs a sign-in shows as `needs sign-in` in `/mcp` and `rho mcp list --connect`. A client such as Rho UI signs it in with [`rho/mcp/login`](/protocol#signing-in-to-an-mcp-server), which opens your browser on the client's machine; the daemon may run on another. Once you approve, the sessions that wait for the server start it, without a reload.
- **`rho run` in a terminal.** A server with an `oauth` table opens your browser by itself the first time it starts, and Rho prints the authorize URL. A server without one never does: sign it in from a daemon client, or add an empty `oauth` table.

Nothing else opens a browser: not a daemon session, an agent's worker session, `rho run` without a terminal or in CI, `rho mcp list --connect`, or `rho mcp show --connect`. A server of a [plugin](#plugin-provided-servers), or one an ACP host passes in, never uses OAuth.

Rules the flow holds to:

- Every OAuth endpoint must use HTTPS, or plain HTTP only on loopback. A discovery document cannot move any leg of the exchange onto plaintext HTTP, even if the MCP URL itself sets `allow_insecure_http`.
- A server that publishes no metadata is refused. Rho does not guess authorization endpoints from the MCP URL.
- The authorization server metadata must carry an issuer that matches where it was discovered, and tokens minted by a previous issuer are discarded if a server is repointed.
- The redirect goes to a loopback listener on one exact callback path and must carry the login's CSRF state, so a stray browser request cannot finish the login. Rho binds that listener itself, or, for `rho/mcp/login`, the client may bind one on its own machine and hand the redirect over; the daemon checks it the same way.
- Discovery, loading or refreshing stored credentials, and registration are each bounded at 60 seconds, and the browser login at 5 minutes, so a sign-in nobody finishes cannot hang anything. A server's start counts discovery and its stored credentials inside its 120-second startup budget, except `rho run`'s browser login of a server with an `oauth` table, which runs before it.
- Tokens never reach config, `rho mcp list --json`, `rho mcp show`, or logs.

A configured `Authorization` header, in `headers`, `headers_from_env`, or `headers_from_secret`, wins over OAuth and suppresses it entirely. You already said which credential to send, so Rho sends it and never signs in.

## Handshake

Rho identifies itself in `initialize` as `rho` with the running version, and declares the client capabilities it actually answers:

- `roots`: Rho advertises the session workspace as one `file://` root. The declaration sets `listChanged: false`, because a session's workspace never changes and Rho would never send the notification.
- `elicitation`: declared only in a run that can put a question in front of a person, and only in form mode with `schemaValidation: false`. See [Questions from a server](#questions-from-a-server).
- `sampling`: not declared. See [Completions for a server](#completions-for-a-server).

Rho never declares a capability it would then always refuse. A run that cannot show a questionnaire, such as `rho mcp list --connect` or an automation run started without a host-input responder, declares no `elicitation`, so a well-behaved server never asks.

A server's `instructions` from `initialize` reach the model. Rho fences each server's text in the system prompt and marks it as documentation from that server, not as instructions from the user.

## Server logs

Set `log_level` on a server to send `logging/setLevel` after the handshake. Levels are `debug`, `info`, `notice`, `warning`, `error`, `critical`, `alert`, and `emergency`. Leaving it unset keeps the server's own default.

```toml
[mcp.servers.indexer]
transport = "stdio"
command = "indexer-mcp"
log_level = "info"
```

Server log messages enter Rho's tracing output under the `rho::mcp::server` target with the server identity and the server's logger name. Severities above `error` map onto `error`. A server that does not declare the `logging` capability is left alone.

## Discovery and tool calls

Enabled servers initialize independently. Interactive sessions paint the TUI first and connect in the background. Composer text, slash commands, and pickers stay available while that happens. Pressing `enter` on a model prompt waits until connect finishes or times out, then starts the turn so the model sees the discovered tools. Automation (`rho run`) still connects before the first request.

Each server has a two-minute startup budget for connection, handshake, and discovery. A timeout logs the server identity and limit. Rho does not retry during startup. A malformed entry, failed executable, failed connection, authentication error, handshake error, or `tools/list` error disables only that server. Other MCP servers and built-in tools continue to load. After a session is established, discovery failures and timeouts attempt a bounded close instead of relying only on Drop.

Rho attaches a progress token to every tool call, so a server may report `notifications/progress` against it. Progress reaches the tool card while the call runs. Counts appear only when the server supplies a total.

Cancelling a turn sends `notifications/cancelled` for the in-flight call, so the server can stop its own work instead of continuing on an abandoned request. The same happens when a call exceeds its two-minute budget.

Streamable HTTP sessions are pinged once a minute, because an idle proxy can drop a remote connection with no local signal. A failed ping appears in `/mcp` and `rho mcp show`. Stdio servers need no ping: a dead child is observable directly.

Rho exports discovered tools as:

```text
mcp__<server_identity>__<tool_name>
```

Components containing only ASCII letters, digits, `-`, and `_` remain unchanged unless they contain the `__` separator or start or end with `_`, so a server named `t3-code` exports `mcp__t3-code__<tool_name>`. Rho encodes every other component as `_rho_` followed by the lowercase hexadecimal UTF-8 bytes. The leading-underscore rule reserves that prefix for the codec. This encoding keeps distinct server and remote tool names distinct. The system prompt lists each connected server with its exact exported prefix, and descriptions include the owning server identity for diagnostics. `allow` is an optional allowlist; `deny` always wins.

OpenAI and Anthropic reject tool names longer than 64 characters. Rho shortens a longer exported name to its first 53 characters, less any trailing `_`, followed by `___` and the first 8 hexadecimal digits of the full name's SHA-256 hash. For example, server `chrome-devtools` with tool `performance_analyze_insight_for_extended_trace_sessions` exports as `mcp__chrome-devtools__performance_analyze_insight_for___` plus the hash. A shortened tool's description names its remote tool, so `tool_search` still finds it by that name, and tool cards show the server and remote tool from the session's MCP inventory. If two shortened names collide, Rho keeps the first tool and counts the other as a skipped collision, which `rho mcp show` reports.

Hosts and servers often spell these names their own way. T3 Code, for example, writes `mcp__t3_code__task_status`. Codemode's `call_tool`, `call_tools`, and `describe_tool` accept such a spelling when it names exactly one registered tool. Rho compares names after decoding `_rho_` escapes and treating every character other than an ASCII letter or digit as `_`, so scripts can also use hex names from sessions saved before hyphens stayed readable. Shortened names match only exactly. An exact name always wins. A spelling that matches two tools is rejected as unregistered rather than guessed. Hooks, approvals, and tool cards only ever see the registered name.

MCP tool calls use Rho's native tool registry, cancellation, and shutdown path. MCP error results and transport failures become tool failures without stopping sibling servers.

### What holds these tools

Rho checks its own tools before they act. It does not check an MCP server's tools the same way, because it can't see what they do:

| Setting | MCP tools | OpenAPI tools |
| --- | --- | --- |
| [Permission mode](/configuration/permissions) | Not held, in any mode, Plan included. | Not held, in any mode. |
| An [agent's `tools` list](/subagents) | Not held. | Not held. |
| `before_tool_use` [hooks](/hooks) | Not held, also by a hook without `tools`. | Held by a hook without `tools`. |
| `after_tool_use` hooks | A hook without `tools` hears of them. | A hook without `tools` hears of them. |
| The server's or source's own `allow` and `deny` | Held. | Held. |

[OpenAPI tools](/integrations/openapi) send only `GET` and `HEAD` requests. An MCP tool can do whatever its server can, so list the tools an agent must not call under that server's `deny`, or turn the server off. A hook can't name either kind in its `tools` yet.

### Tools that only read

You can say which tools of a server only read. **In this version the mark holds nothing back yet:** every tool still runs as the table above says. Later versions let only marked tools run where only reading is allowed, such as in Plan.

In the TUI, open `/mcp`, press `Enter` on a connected server and turn single tools or **Whole server** on or off. In the config, `read_only` lists them by the names the server gives them:

```toml
[mcp.servers.tracker.tools]
deny = ["delete_issue"]
read_only = ["search", "get_issue"]
```

`read_only = ["*"]` marks the whole server, tools it adds later included. A `*` beside names means the same. A name the server doesn't have marks nothing and is no error. A mark counts at once, also in sessions that are open, and doesn't restart the server.

- **The mark is yours.** A server can say of a tool that it only reads (`readOnlyHint`). `/mcp` shows that and offers to mark those tools while you have marked none, but it marks nothing without your yes.
- **Only a server in your own config can be marked.** A plugin's server, or one a client brings to a session, can't be, so a plugin can't mark its own tools. Add the server to your config to mark its tools.
- **It is no sandbox.** A marked tool can still do whatever its server does. An agent with a shell can edit the config file, and the marks in it.
- **Rho 3.34.0 and older don't start a server whose config has `read_only`.** Update Rho on every machine that shares the config before you mark tools. Taking the last mark away in `/mcp` removes `read_only` again.

### Tool declarations

Rho reads more than the name, description, and input schema:

- **`title`** appears in the exported description, so the model sees the readable name next to the server identity.
- **Annotations** (`readOnlyHint`, `destructiveHint`, `openWorldHint`) appear as `Server hint:` lines in the description and as notices on the tool card. They are hints from a server Rho does not control, so they never relax a permission or skip an approval.
- **`outputSchema`** sets a contract. A server that declares one must return `structuredContent` that validates against that schema; a missing or invalid result fails the call rather than passing a half-answer to the model.

Rho validates and compiles output schemas during tool discovery, after applying the configured tool allow/deny filters. An invalid or over-budget schema on a selected tool fails initial discovery with the server and tool named in the error. If a later refresh contains such a schema, Rho logs the rejection and keeps the previous tool definitions unchanged. Excluded tools do not block discovery or refresh.

### Results

Each content block is rendered for what it is, rather than serialized as a JSON envelope:

| Block | What the model reads | What the card shows |
| --- | --- | --- |
| `text` | the text | the text |
| `image` | `[image image/png, 41.2 KB]` | the image |
| `audio` | `[audio audio/wav, 1.1 MB]` | the descriptor |
| `resource` (text) | `[resource <uri>]` and the body | the same |
| `resource` (blob) | `[resource <uri>] [resource <mime>, <size>]` | the image, if it is one |
| `resource_link` | the URI, name, and description | the same |

Binary payloads never reach the model as base64. A returned image rides on the tool card as an asset, and the model gets a short descriptor it can reason about. The card shows one image, so Rho keeps only the first image that fits a 4 MiB encoded-byte budget and describes later or oversized images without retaining their bytes.

When a result carries `structuredContent`, that JSON is what the model reads. Servers are asked to mirror structured content as text for older clients; Rho drops the mirrored copy so one result does not cost the context twice.

### Tool lists that change mid-session

A server that declares `tools.listChanged` may send `notifications/tools/list_changed`. Rho re-runs `tools/list` for that server and reconciles the result:

- **Revised tools** keep working. A new description or input schema reaches the model on the next turn, because Rho reads each tool's definition when it builds a turn.
- **Withdrawn tools** stay registered under their exported name and fail with a clear reason if called.
- **Added tools** do not join a running server's tools. `/mcp` and `rho mcp show` list them, and [`/mcp reload`](#reloading-servers) restarts the server so the model can call them.

## Prompts

A server that declares the `prompts` capability offers its prompts as slash commands:

```text
/mcp:<server_identity>:<prompt_name>
```

They appear in the command palette next to built-in commands, prompt templates, and skills. Rho lists a server's prompts once, at connect, so typing `/` matches without a round-trip. `notifications/prompts/list_changed` refreshes the list.

Arguments follow the command. A prompt that takes exactly one argument takes everything you type as that argument's value, because `key=value` for a single field is friction with no purpose:

```text
/mcp:docs:search how do sessions resume
```

A prompt with several arguments reads whitespace-separated pairs:

```text
/mcp:tickets:triage id=4821 severity=high
```

Leaving out a required argument reports which one is missing and starts no turn.

### Argument suggestions

A server that also declares the `completions` capability can suggest values for
the argument you are filling in. Put the cursor in a value and the palette
offers what the server sent back:

```text
/mcp:tickets:triage id=4821 severity=hi
                                    ^ high, highest
```

Picking one replaces that value alone. The command and any other arguments you
have already typed stay as they are.

The suggestion is a round-trip, so it arrives a moment after the keystroke that
asked for it. Rho keeps one request in flight at a time and reuses answers it
already holds, so typing fast costs one request per reply rather than one per
character. A server that declares no `completions` capability is never asked,
and a request that fails or arrives late simply leaves the palette empty:
nothing blocks, and no error interrupts what you are writing.

Rho fetches the prompt when you submit, not when you complete the command, because `prompts/get` is a round-trip to the server. The returned messages become one user turn. A message the server marked as coming from the assistant is labelled as such, so the model reads it as prior context rather than as a request from you. Prompt text is capped by `max_output_bytes`, like tool output.
## Resources

Tools are for the model. Resources are for you: a server publishes documents,
records, or images, and you decide which of them a message carries.

At connect, Rho lists the resources of every server that declares the
`resources` capability, from both `resources/list` and
`resources/templates/list`. The listing is held for the session and re-listed
when a server sends `notifications/resources/list_changed`, so matching a
resource costs no round-trip.

### Picking one

Type `@` in the message box. The palette that already completes workspace file
paths also offers server resources, matched on their URI against whatever you
type after the `@`. Resources are listed first, because a workspace holds far
more files than a server holds resources.

Each row shows the resource URI, the server that offers it, and the server's own
name for it. Enter or Tab picks the highlighted row.

What picking does depends on the row:

| Row | What Enter does |
| --- | --- |
| workspace file | writes `@path` into the message, unchanged from before |
| resource | reads it from the server and attaches the content, removing the `@` token |
| resource **template** | writes the template URI into the message for you to fill in |

A template URI carries [RFC 6570](https://www.rfc-editor.org/rfc/rfc6570)
placeholders, such as `db://users/{id}`, so there is nothing to read until you
replace them. Rho inserts it as text and marks the row `· template`.

### While the read runs

`resources/read` is a round-trip, so the resource appears in the composer right
away as `[resource: <uri> · reading]`. You can keep typing. The message cannot be
sent until the read finishes, and Backspace on the attachment cancels it, the
same as any other attachment.

A read that fails removes the attachment and reports the reason, so the composer
never gets stuck holding a resource that never arrived.

### What arrives

| What the server returned | What the message carries |
| --- | --- |
| text | a text attachment holding the body |
| a single `image/*` blob | an image the model can look at |
| any other blob | a text attachment holding `[resource <mime>, <size>]` |
| several bodies | one text attachment holding all of them |

Image blobs are passed to the provider exactly as the server encoded them.
Resource text is capped by the same `max_output_bytes` limit as tool output, so
one large resource cannot swamp the turn it joins.
## Questions from a server

A server may interrupt a tool call with `elicitation/create` to ask the user something. Rho shows the request as a form on the tool card that caused it, titled with the asking server's identity so it is never mistaken for one of Rho's own questions.

An elicitation is for the user alone, since the server takes any answer as the user's consent. The session that started a daemon session may answer that session's other questions through the `sessions` tool's `answer` action ([sessions](/sessions)), but not an elicitation: the daemon refuses that answer and the form stays open until a person answers it.

**How Rho decides which call the question belongs to.** The protocol carries nothing in an `elicitation/create` that names the `tools/call` it came from. Rho therefore records the in-flight calls of each session and answers only when exactly one call is running on that server. With no call running, or with several, Rho declines rather than interrupting a caller it guessed at. Two servers asking at the same time never confuse each other, because the record is per session.

**What Rho does with the answer.**

| What happened | What the server is told |
| --- | --- |
| The user filled the form in | `accept`, with the answers typed to the schema |
| The user dismissed the form | `cancel` |
| Rho could not ask, or could not type the answer | `decline` |

Rho declines rather than failing the request, because a decline is a first-class MCP answer that lets the server carry on without the information.

Under [`rho acp`](/integrations/acp/reference#questions), the editor host draws the form. Its `decline` and `cancel` reach the server as `decline` and `cancel`, and the turn continues.

**Fidelity limit.** Rho's questionnaire is choice-only: every question is a list of values, optionally with free text, and every answer arrives as text. An elicitation schema is richer than that, so the mapping is lossy in one direction:

| Schema field | What the user sees |
| --- | --- |
| `enum` (single or multi select) | the choices, with titles when the schema supplies them |
| `boolean` | a yes/no confirm |
| `string` | free text |
| `number`, `integer` | free text, parsed back to a number |

Constraints such as `minLength`, `minimum`, `maxItems`, and `format` are shown to the user as help text and are **not enforced**, which is why Rho declares `schemaValidation: false`. Rho does guarantee the JSON *type* of every field it sends back: a `number` field never returns the string `"3"`. An answer that cannot carry its declared type declines the request instead of sending something the server did not ask for.

A schema Rho cannot render at all, such as one with no properties or an enum with no values, is declined whole rather than shown as a partial form. URL-mode elicitation is always declined: Rho opens no browser, and accepting without opening one would tell the server the user had answered.

While a form is open, the tool call's two-minute budget is paused. The budget exists to bound an unresponsive server, and a turn waiting on a person is not unresponsive.

## Completions for a server

Rho does not answer `sampling/createMessage`. It declares no `sampling` capability and rejects the request.

Rho 2.x answered sampling for a server set to `sampling = "ask"`. Rho 3 still accepts that key, so your config loads, but it has no effect.

## Serving rho to other agents

`rho mcp serve` works in the other direction. It serves Rho's sessions to Claude Code, Codex, or another Rho session, which can then start sessions, wait for their turns, and read the answers. [MCP server](/mcp-server) covers [registering it over stdio](/mcp-server#registering-over-stdio), [following a turn](/mcp-server#following-a-turn), the [limits](/mcp-server#limits), and [serving over HTTP](/mcp-server#over-http) with tokens.

## Inspect status

There is no marketplace in Rho. Configure servers in the selected config file, then inspect config or live load status:

- **Interactive:** `/mcp` lists configured servers, transport, status, errors, exported tool names, and any prompts and resources the server offers, for the current session. `Enter` on a connected server opens its tools, where you mark [those that only read](#tools-that-only-read). A server that is still connecting shows as connecting, not as a failure. `/mcp reload` [reloads the servers](#reloading-servers) first, and `/mcp login <server>` [signs one in](#oauth). `/doctor` includes an MCP health row.
- **CLI:** `rho mcp secret set` and `rho mcp secret delete` store and delete a server's [stored secrets](#stored-secrets). `rho mcp list` prints configured servers from the selected config and plugins without starting them. `rho mcp show <id>` prints one server, including its prompts and resources when started with `--connect`. Pass `--connect` on either command to start enabled servers and report live status and discovered tools. Both accept `--json`.
- **Protocol:** a daemon client, such as a settings screen, reads the same listing with [`rho/mcp/list`](/protocol#configured-mcp-servers-and-hooks), without a session. It also shows how the last session on that daemon to start each server found it. A loaded session's live status is in `rho/session/mcp`. `rho/session/mcp/reload` reloads its servers. `rho/mcp/probe` starts one saved or draft server once to test it, without writing `config.toml` or a stored secret.

Use `/mcp` when you already have a session open. Use `rho mcp list` from a shell to verify config before starting the TUI, and `rho mcp list --connect` when you need a live probe.

## Reloading servers

A session connects its servers when it opens. `/mcp reload` brings a running session's servers in line with the config as it is now, so a server you added, edited, enabled, or gave a [stored secret](#stored-secrets) reaches the session without opening a new one:

- **Kept.** A server keeps running, with its state, when it is still connected and would start the same way: its config, the variables its `env_from_env` or `headers_from_env` name, and its stored secrets are unchanged, its tool list has not changed since it started, and its keepalive has not failed. A stdio server also keeps running only while the session's `PATH`, which finds its command, is unchanged. A server that crashed restarts. When the credential store cannot answer for a connected server, Rho cannot tell whether it would start the same way, so it keeps the server running rather than restart it into the same failure.
- **Started.** Every other enabled server starts, restarting the ones that ran. Servers stop before any start, so one that holds a port or a profile lets go of it first.
- **Stopped.** A server the config no longer enables closes, and its tools leave the session.

The model sees the new tools on its next request. A reload that started or stopped a server rewrites the system prompt, which names the servers, so the next request pays for the prompt again. Rho reloads between turns only; during a turn, the daemon refuses. A config that does not load leaves the servers as they were. A daemon client asks for the same with [`rho/session/mcp/reload`](/protocol#reloading-a-session-s-mcp-servers).

The agent can reload too. Its `mcp_reload` tool, which it calls through `codemode`, does the same reload during a turn, so an agent that just added a server to config, or [asked you for its secret](#stored-secrets), can bring it up without you running `/mcp reload`. It answers with what it kept, started, and stopped, and which servers still wait for a secret. The servers start right away; their tools join the session when the turn ends, and the model can call them from its next turn. The tool needs no approval: it starts only what config already names, as opening a session does, and editing that config is what asks.

An agent a session starts connects the servers config names when that agent starts, not the ones its parent opened with. This covers a subagent, a follow-up of a finished one, `/agent:<name>`, and a workflow run's agent nodes. So after you edit config, an agent can have different servers from an older session that started it, until you reload that session. Servers the session's client passed in stay with it and its subagents. When the config does not load, the agent starts without any of its servers, and a notice in the agent's transcript names the file and the command that shows what is wrong with it.

## Runtime differences

| Where the agent runs | Your MCP servers |
| --- | --- |
| Rho's own loop | Rho runs them, and the agent calls their tools through `codemode`. |
| A [daemon session](/daemon#external-agent-sessions) on Claude Code, Antigravity or Kiro | The same: Rho runs them, and the agent calls their tools through the `codemode` Rho serves it. `/mcp reload`, `mcp_reload`, prompts and resources are not available there. |
| A subagent on Claude Code, Antigravity or Kiro that a session's `agent` tool started | The same, as in a session. |
| A workflow node on Claude Code, Antigravity or Kiro | Not available. |
| Devin | Not available: Devin works on its own cloud VM. |

Rho never passes its MCP configuration to another runtime, so a server doesn't run twice because of Rho. Kiro also loads the servers of its own configuration, so one you configured in both runs in both.

## Plugin-provided servers

[Agent Plugins](/integrations/plugins) packages can declare MCP servers in a
`mcp.json` file. Rho translates valid entries into the same configuration
model above, so transports, startup budgets, tool namespacing, permissions,
failure isolation, and shutdown behave identically. Plugin servers appear in
inventories as `<plugin-name>/<server-name>` and expand the `${PLUGIN_ROOT}`
and `${PLUGIN_DATA}` placeholders. Discovery does not create `${PLUGIN_DATA}`.
Rho creates it immediately before it starts each enabled stdio server. If directory preparation fails, Rho disables only that server. A plugin with no valid MCP servers adds no MCP startup work, and the zero-server fast path above still applies. Servers from a project's plugin packages start only in trusted workspaces (`RHO_TRUST_PROJECT_PLUGINS=1`).
