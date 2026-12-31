---
title: Usage ledger
---

Rho's usage ledger is a durable, provider-neutral SQLite interface for accounting tools. It is separate from session persistence and is not rebuildable from transcripts. Rho writes one row for each provider request across interactive, automation, delegated-agent, compaction, and title-generation paths.

## Location and access

The database is `~/.rho/usage.sqlite3` by default. Setting `RHO_HOME` changes Rho's data root, including the ledger, to `$RHO_HOME/usage.sqlite3`. Rho creates the data directory and database with mode `0700` and `0600`, respectively, on Unix.

In the interactive TUI, `/spend` reads this database (read-only) and summarizes spend and usage by provider, model, purpose, and time range. See [interactive TUI commands](/interactive-tui).

The database uses WAL mode and a five-second busy timeout. Multiple Rho processes can write concurrently, and reporting tools can use SQLite's read-only mode while Rho is active. Readers should tolerate normal SQLite `-wal` and `-shm` sidecar files.

Each Rho process keeps one write connection open and commits with `synchronous=NORMAL`. A committed row survives a Rho crash or kill. A power loss or operating-system crash can drop the most recent rows that SQLite has not yet checkpointed into the main database file.

## Compatibility and schema

`PRAGMA user_version` versions database migrations. Version 1 contains `usage_events`; each immutable row also has a `schema_version` for row-semantics evolution. Version 2 adds `compaction_events`. Rho builds that predate version 2 reject an upgraded ledger: they stop recording usage and `/spend` reports an error until they are updated. Future schema changes should be additive, and existing columns will be preserved. Readers should ignore columns they do not recognize and reject a `user_version` newer than they support.

Each row represents one actual provider request. `event_id` is the primary key, and writes use `INSERT OR IGNORE`, so retrying persistence with the same event is safe. A separately billed provider retry has a different event ID and its own row.

| Column | Semantics |
| --- | --- |
| `event_id` | Stable opaque request-event identity. |
| `schema_version` | Semantics version for this row, initially `1`. |
| `occurred_at_ms` | UTC Unix timestamp in milliseconds. |
| `session_id`, `parent_session_id`, `run_id` | Optional Rho execution identities. |
| `step_index`, `attempt_index` | Optional one-based orchestration step and provider-attempt indexes. |
| `workspace_path` | Optional workspace identity as recorded by the caller. |
| `provider`, `model` | Exact provider and model identities used for the request, without pricing aliases. |
| `purpose` | Open string describing why the model was called. Documented values are `agent`, `subagent`, `compaction`, `title`, `advisor`, `side`, and `suggestion`. A `title` or `side` request runs in a session of its own: its `session_id` is that session's, and `parent_session_id` is the session it worked for. |
| `request_outcome` | `completed`, `failed`, or `cancelled`. Usage observed before failure or cancellation is still recorded. |
| `input_tokens` | Uncached input tokens. |
| `output_tokens` | Output tokens. |
| `cache_read_tokens` | Provider-reported cache-read tokens. |
| `cache_write_tokens` | Provider-reported cache-write tokens. |
| `total_tokens` | Provider-reported total. It is not recomputed or redistributed. |
| `cost_usd_micros` | Provider-reported USD micros, stored without floating-point conversion. Local estimates are not stored. |
| `rho_version` | Optional Rho version that wrote the row. |

All token and cost fields are independently nullable. `NULL` means the provider did not report that value and is distinct from zero. Cache categories are preserved as reported and are not added to `input_tokens`. `ModelUsage::context_window` is not request consumption and is not stored. Rust `u64` values larger than SQLite's signed 64-bit integer maximum are rejected, and no partial row is inserted.

## Compaction events

`compaction_events` has one row per compactor call, including failed and cancelled ones, for comparing compaction tiers. The provider requests a compaction sends also appear in `usage_events` with purpose `compaction`. Rho inserts the row when the compactor returns. In the interactive TUI it fills `next_prompt_tokens` once the next response reports usage, and the `reread_*` columns when the window ends or the session exits with the window still open. A `reread_tool_calls` below `reread_window` is a partial window. Every other column is written once.

| Column | Semantics |
| --- | --- |
| `event_id` | Opaque identity of this compactor call. |
| `occurred_at_ms` | UTC Unix timestamp in milliseconds when the call started. |
| `session_id`, `parent_session_id`, `run_id`, `workspace_path` | Optional Rho execution identities, as in `usage_events`. |
| `outcome` | `completed`, `failed`, or `cancelled`. `completed` means the compactor returned a replacement. |
| `trigger` | `automatic`, `manual`, or `context_overflow`. Idle auto-compaction before a prompt records `manual`. |
| `tier` | `elision`, `native`, `text_summary`, or `unchanged`; for a failure, the tier that failed. `NULL` if no tier ran. |
| `request_path` | For text summaries, the last request tried: `session_history`, `transcript`, or `summarizer`. |
| `model` | `provider/model` that served the last compaction request, if any. |
| `elided_tool_results` | Tool results replaced with recall stubs in the result. |
| `context_tokens` | Calibrated context tokens of the history handed to the compactor. |
| `prompt_tokens`, `output_tokens`, `cache_read_tokens`, `cost_usd_micros` | Provider-reported usage summed over every request this call sent, including failed attempts. `prompt_tokens` is inclusive of cache reads and writes. |
| `latency_ms` | Wall-clock duration of the compactor call. |
| `next_prompt_tokens` | First provider-reported prompt size after the commit. |
| `reread_window` | Tool calls watched after the commit, currently 24. |
| `reread_tool_calls` | Tool calls seen, at most `reread_window`. Lower when a later compaction, a session change, or exiting Rho ended the window early. |
| `reread_repeated` | Seen calls that repeat a `read_file` path or shell command whose result the compaction removed. |
| `reread_tracked` | Distinct removed `read_file` paths and shell commands being watched. |
| `rho_version` | Rho version that wrote the row. |

The follow-up columns are `NULL` when they were never collected: a failed or cancelled compaction, a headless or ACP run, or an interactive session that exits before the SDK commits the compaction. After a commit, exiting mid-window writes the partial `reread_*` counts instead of leaving them `NULL`.

## Aggregate history

The [daemon history read](/protocol#usage-history) counts each recorded attempt
in the UTC period once, including failures, retries, helpers and forks. It does
not join saved chats or add compaction summaries. Deleting a chat does not
remove recorded activity. A missing ledger gives an empty series list, not
proof of zero usage. Recording can fail, and external activity can be absent.

Reported costs win, including zero. Otherwise built-in Ollama counts as local
zero. Estimates use the built-in model's cached API rates (possibly stale),
including built-in price overrides and the applicable context tier. A custom
provider, such as CLIProxyAPI, uses the cached rates of the model its
`maker/model` ID names. A route without a price may borrow the first priced route with the same model leaf in
provider/model order across the ledger. Unlike `/spend`, this read uses UTC
completed hours, never reads configured overrides or custom host settings,
and does not discover aliases, initialize caches or contact providers. A busy
catalog leaves prices unavailable. Estimates can differ and may change when
cached rates change. SQLite may create its usual WAL coordination files even
when the ledger is opened read-only.

Missing component counts or rates for nonzero components make an estimate
incomplete. When incomplete and no positive token count has a rate, the
request is unpriced. Cost is not a subscription charge or cache savings.

## Privacy

The ledger stores accounting and execution identity metadata only. It must never contain prompts, responses, reasoning, tool arguments, credentials, provider payloads, or transcript content. Workspace paths and caller-provided identifiers may still be sensitive metadata, so access is restricted by filesystem permissions.
