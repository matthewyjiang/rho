---
title: Web access and related tools
---

Parent: [Tools and workspace](/tools-workspace).

Web tools let the agent search the public web and fetch pages, files, GitHub
targets, and PDFs without stuffing every full body into the prompt. Small
results stay inline. Larger or multi-target bodies land in a session sidecar
under a `responseId`, and `get_search_content` pulls them back by exact
selectors from the prior tool result.

Do not open web-access cache directories with `read_file`. Use
`get_search_content` with the returned `responseId`. Rho's own loop calls it
through [`codemode`](/tools-workspace/codemode).

```mermaid
flowchart TD
    need[Need external content] --> pick{Which tool?}
    pick -->|Find sources| search[web_search]
    pick -->|Open known targets| fetch[fetch_content]
    search --> summary[Inline summary]
    search --> store[Sidecar under responseId]
    fetch --> inline{Fits output limit and one target?}
    inline -->|yes| body[Inline readable body]
    inline -->|no| store
    store --> get[get_search_content]
    get --> full[Selected stored text]
```

## Tools

| Tool | Role |
| --- | --- |
| `web_search` | Search the web. Returns a short summary and a `responseId`. |
| `fetch_content` | Fetch one or more URLs, local paths, GitHub targets, PDFs, or video targets. |
| `get_search_content` | Read stored snippets or bodies from a prior `web_search` or `fetch_content` call. |

### `web_search`

- Follows the user's [search mode](/configuration/web-search): `auto` prefers
  native search when the active chat path supports it; `backend` always uses
  the selected backend; `off` disables web search.
- Uses one configured backend (`openai`, `exa`, `brave`, or `firecrawl`) when
  native search is not selected. A failed request does not switch services.
- Backend selection belongs to configuration, not model-supplied tool arguments.
- Stores snippets by default under the returned `responseId`.
- Stores full source pages only when `includeContent` succeeds and the provider
  returned fetchable URLs.
- The summary stays inline as numbered `title` / url / snippet lines under a
  `responseId` header. Pass a hit’s number as `urlIndex` to `get_search_content`.
  Numbers start at zero and continue across queries. A query with no hits
  still occupies one index for its stored message.

### `fetch_content`

Accepts `url` or `urls`, plus optional `prompt`, `timestamp`, `frames`, and
`forceClone`.

| Target | Behavior |
| --- | --- |
| `http` / `https` page | Fetch text under SSRF rules. PDFs use the shared [document extractor](/tools-workspace/documents-and-images). |
| Local path | Read through the workspace; documents extract the same way as `read_file`. |
| GitHub repo, tree, file, or commit | Uses the GitHub API by default. Set `forceClone` to clone a repo, tree, or file URL locally instead (not commit URLs); only files inside the clone are read, after following links. On Windows, a cloned repository's links aren't created: each is a text file that holds its target. |
| YouTube or local video | Optional video path. `timestamp` is a point or range such as `23:41` or `23:41-25:00`. `frames` defaults to 6 and clamps to 1–12. |

A single successful target returns compact text: a `responseId` header, optional
`url` / `title` lines, then the readable body when it fits the
[tool output limit](/configuration#tool-output-limit). Oversized bodies add a
`truncated` line and keep a prefix. Multi-target results list `urlIndex`
selectors under the same `responseId` for `get_search_content`.

### `get_search_content`

Requires `responseId` (32 lowercase hex characters). Optional selectors must
match the prior result exactly:

| Selector | Meaning |
| --- | --- |
| *(none besides `responseId`)* | Default stored payload for that id |
| `url` / `urlIndex` | Exact URL or index from the prior result |
| `query` / `queryIndex` | Exact original `web_search` query or `fetch_content` prompt, or its index |

`query` is not a free-text keyword search over page bodies. Unknown selectors
fail with the available selectors listed.

## Storage

Rho saves pages and search results in the session’s `web/content/` folder.
GitHub repositories fetched with `fetch_content` also go under `web/`.
Deleting the session removes both. Older flat transcripts use a `*.web/`
folder beside the transcript.

A fork can look up its parent’s `responseId` values. It saves new results in
its own folder, as do saved subagents. Sessions without a file still use
`~/.rho/web-access/`. Rho also looks there for older IDs. Deleting a session
doesn’t remove shared files.

Cache files are private to Rho. They are available only while the cache entry
exists. If a `responseId` is unknown, re-run `web_search` or `fetch_content` for
the original query or URL.

## Network safety

HTTP and HTTPS fetches resolve the host first and connect only to addresses that
passed the check. Private, loopback, link-local, and other non-global addresses
are refused by default. `localhost` and `*.localhost` are blocked by name.
Redirects are not followed blindly; each hop must pass the same checks.

Set `RHO_SSRF_ALLOW_RANGES` to a comma-separated list of CIDRs only when a TUN or
fake-IP proxy requires it, for example `198.18.0.0/15`. Do not open all private
space for ordinary use.

## Provider-hosted X Search

When the active model provider is SpaceXSI, Rho attaches SpaceXSI's hosted `x_search`
tool on every model turn. That tool searches X (x.com) posts, users, and threads
server-side. It is separate from client `web_search`:

- Not part of the agent tool allowlist
- Still present when client tools are restricted or empty, while the session
  uses SpaceXSI
- Added on the next turn after a switch to SpaceXSI, removed when the session leaves
  SpaceXSI
- Activity streams as typed `HostedToolActivity` events with `name: "x_search"`

SpaceXSI sessions can also attach hosted `image_generation` (default on; see
`[xai] image_generation`). Details: [SpaceXSI provider](/providers/xai).

## Related tools

These are not web-access tools, but older notes mixed them into this page:

| Tool | Where to read |
| --- | --- |
| `advisor` | [Advisor mode](/configuration/advisor-mode) |
| `rho` | Read-only harness diagnostics; its input schema lists and describes each action |
| `workflow_command` | Host-only workflow process tool; see [workflow runtime](/workflows/runtime) |

## Related

- [Documents and images](/tools-workspace/documents-and-images) - PDF and Office
  extraction used by `fetch_content`
- [Web search config](/configuration/web-search) - modes, backends, and endpoints
- [Tool output limit](/configuration#tool-output-limit) - inline size before
  collapse or `responseId` handoff
