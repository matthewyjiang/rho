---
title: Auto compaction
---

Parent: [Configuration](/configuration).

`auto_compact` summarizes older conversation history when the estimated context approaches the model's effective window. It is on by default. Change it under `/config` → **Context**, or in `[compaction]`. To opt out, set:

```toml
[compaction]
auto_compact = false
```

Models without a known context window get no automatic compaction or overflow recovery, whatever this setting says. Use `/compact` for them.

## Threshold and target

The threshold is where Rho aims to switch to a shorter conversation. The target is how much of the conversation to keep. By default Rho chooses both from the model's effective context window, and `/config` shows them as `Automatic`:

| Context window | Compacts at | Down to |
| --- | --- | --- |
| 450,000 tokens and more | 40% | 6% |
| 100,000 to 449,999 | 60% | 15% |
| under 100,000 | 85% | 50% |

Rho starts writing a summary in the background up to 13,000 tokens before the threshold, or 4% of the gap between threshold and target if that is smaller. At the threshold, Rho switches between model steps, keeping everything added since the summary began verbatim. If the summary is late, the agent can keep working for another 10% of that gap, up to the window size, before it waits. For a million-token window, Rho starts at 387,000, aims to switch at 400,000 and waits at 434,000.

A summary shares the turn’s agent slot and can finish without counting toward `agent_concurrency` once the turn lends its slot or ends. It stays in memory until used: unloading the session, restarting the daemon, replacing history, switching models or starting a manual compaction discards it. Switching models uses the new window's row at once.

To use numbers of your own for every model, set them in percent of the window:

```toml
[compaction]
compact_threshold_percent = 70
compact_target_percent = 30
```

The target must stay below the threshold. A value at or above it is a load error, and `/config` refuses to save one.

If you set only one, the other is no longer automatic, and `/config` shows the number in use:

| You set only | The other is |
| --- | --- |
| a threshold above 50 | a target of 50 |
| a threshold of 50 or less | a target of half the threshold |
| a target below 85 | a threshold of 85 |
| a target of 85 or more | a threshold halfway between the target and 100 |

To go back to automatic, clear both in `/config` or remove both lines.

`/compact` and overflow recovery aim for the target too, or for half the current context when that is smaller. Rho keeps the recent verbatim tail by token budget and safe tool-call boundaries, not by message count.

If the provider rejects a request as larger than the model's context window, Rho compacts and retries that request once. This only happens when `auto_compact` is on. Recovery uses the same half-current retention cap as `/compact`, so it still shrinks history when the configured window is larger than the provider's real limit. If compaction does not shrink the context, or the retry overflows again, the turn fails with the provider error.

When the model provider can't be reached, an automatic compaction, overflow recovery included, waits and asks again as any model request does, up to [`provider_max_retries`](/configuration#behavior) times. `/compact` and `/handoff` ask once.

When the provider's content filter stops a compaction, Rho does not send the conversation again, to that model or to another summary source, and the session stays as it was. If it is too full to go on, switch to another model, go back to an earlier point with `/tree`, or start a new session. A switch asks the model you leave for the summary first; if its filter stops that one too, the [summarizer model](#summarizer-model), if set, or the model you switch to, if Rho runs it, writes it.

While background tool jobs run, automatic compaction and overflow recovery summarize only the history before the earliest running tool call. That call and everything after it stay as they are, so the job's result still lines up with its call when it arrives. Compaction is skipped when nothing new sits before that call: the job started in the conversation's first reply, or that history was already compacted while the same jobs ran.

Changes saved through the daemon, from `/config` or a hand edit of `config.toml`, reach every loaded session before its next model turn. Edits during a model turn or compaction wait for that operation to finish. Applying settings keeps the current provider-calibrated context estimate.

## Updated instructions

A session keeps its agent's instructions while its conversation goes on, which keeps the provider's prompt cache. When you edit the agent, or a Rho release ships a new text of a built-in one, the session moves to the current text the next time its conversation is compacted: by a compaction of any kind, `/handoff`, or a handoff to another model. `/compact` does it right away. The transcript then shows `Instructions updated`.

Only the agent's instructions change. The rest of the system prompt, the tools, the model and the permission mode stay as they are. An earlier point of the session's tree still runs on the instructions it had.

A compaction does not update the instructions of:

- Subagents, workflow agents, a foreground `rho run`, and a session you switched with `/agent:`.
- A session a client opened without Rho's system prompt.
- Sessions on Claude Code, Antigravity, Devin or Kiro, whose agents compact their conversations themselves. A lead on Claude Code keeps the text it started with: start a new session for a new one.
- A session whose agent is gone, invalid, in a project you have not trusted, or now set to another runtime.
- A session whose agent went from `prompt: replace` to `extend`, since it runs without Rho's own prompt. Start a new session.

## What the status line counts

The status line and the checks before prompts and provider steps use the same accounting. After a successful response, Rho uses that request's provider-reported prompt tokens, including cache hits, as a baseline, then estimates messages added since. It does not add prompt usage across requests.

The baseline survives ordinary turns and background metadata refreshes that leave model settings unchanged. History replacement, compaction, or a model or tool change invalidates it. It is not saved. A resumed session uses the local estimate until its first successful response reports usage. Provisional streaming usage from a failed or cancelled request does not replace the baseline.

Text-summary compaction converts the retained-tail budget into local-estimator units using the observed token ratio. The target is approximate. Summary length, fixed instructions, and indivisible tool-call groups can keep the result above it.

## Diagnostics

`/info` includes compaction counts and decisions. For structured output, ask the agent to call `rho` with `action = "compaction"`. The report includes calibrated and local counts, the provider request baseline, window, threshold, target, and the last idle and SDK checks with skip reasons.

The `Last run`, `Run cost`, and `After run` rows (`last_compaction` in structured output) describe the latest compactor call, committed or not:

- **Last run**: trigger (`automatic`, `manual`, or `context_overflow`; idle auto-compaction before a prompt reports `manual`), outcome (`completed`, `failed`, or `cancelled`), tier (`elision`, `native`, `text_summary`, or `unchanged`), the text-summary request path (`session_history`, `transcript`, or `summarizer`, the last one tried), and how many tool results were elided.
- **Run cost**: wall-clock latency, the `provider/model` that served the last request, and provider-reported prompt, output, and cache-read tokens and cost, summed over every request the compaction sent, including failed attempts.
- **After run**: the first provider-reported prompt size after the commit, and a re-read count. For the next 24 tool calls, Rho counts calls that repeat a `read_file` path or shell command whose result the compaction removed, either summarized away or elided. 24 is the p75 gap between a call and its repeat across 135 local sessions. The count is a trend signal for comparing tiers, not a pass/fail gate: some repeats are legitimate, for example after the file changed. Every session collects these follow-up numbers. A session that closes, moves to another node, or switches models before the window ends records the partial count.

Each compactor call is also saved as a row in the usage ledger's `compaction_events` table, so numbers can be compared across sessions. See [usage ledger](/usage-ledger).

A check that requests compaction is not proof that it finished. `Completed` counts committed compactions, including unchanged results. `Last completed` shows the last before and after local token counts and whether they decreased, stayed the same, or increased. This survives resume and appears under `completed` in structured output. Failed or cancelled attempts do not replace the last committed result. Their `compact` card shows the error or cancellation. These diagnostics contain token counts and configuration, not conversation text.

## Tool-result elision

Compaction first tries a cheap tier that needs no model request. Rho replaces the content of old tool results outside the recent tail with a short stub:

```text
[elided tool result: read_file path=src/main.rs · ok · 18342 bytes · recall_id=r3f9c0a1b2d4e5f60; fetch the text with the sessions tool, action=recall]
```

Oldest results go first, and elision stops once the context reaches the target. Results under 1 KiB stay verbatim. Tool results inside the recent tail are never elided. Each tool call keeps exactly one result with the same ID, so the history stays valid for every provider. Images attached to an elided result are removed with it, and the stub counts them.

If elision alone reaches the target, Rho commits the elided history and makes no model request. Otherwise native or text-summary compaction runs on the elided history, so the summary sees the stubs rather than the original tool output. This keeps a large history from overflowing the summary request. The tradeoff is that summaries describe old tool results only by tool, arguments, and status. Like any compaction, elision invalidates the provider prompt cache from the first changed message on.

Before a stub enters the history, Rho saves the original under the session folder in `recall/<recall_id>.json`. The model fetches it with the `sessions` tool, `action = "recall"`, and the stub's `recall_id`. Recall returns the original text in character windows (`start`, `chars`) within the tool output limit, marks it as untrusted tool output, and fails with an error for unknown IDs. Only text is recallable; images removed with an elided result are not. The recall files sit outside the workspace, so checked permission modes may ask for approval, as they do for other `sessions` reads. Recall IDs derive from the tool call ID and content, so they stay stable across resume and branches.

Elision runs only when the stubs can be recalled. It is skipped, and compaction goes straight to native or text-summary compaction, when:

- the agent does not have the `sessions` tool (for example the built-in `explorer` and `reviewer`)
- the session is not saved: `--no-save`, subagents, and automation runs
- the session uses a legacy flat transcript without a session folder
- saving the originals fails

## Text summaries

When elision is not enough and native compaction is unavailable, Rho asks the session model for a summary, unless a [summarizer model](#summarizer-model) is set. The summary always uses the same sections: original request, constraints and preferences, decisions and rationale, files touched and their current state, commands run and test results, errors and fixes, open tasks, and the exact next step. The model may think in an `<analysis>` block first. Rho removes that block before the summary enters context.

The summary goes into history as a compaction summary, labeled by what caused it: automatic, manual (`/compact`), or context overflow. Providers receive it as a user-role message that says it is not a new user message.

A later compaction updates the earlier summary instead of summarizing it again. The earlier summary goes to the model as a previous summary to revise with the newer turns, so detail is not lost at each round.

Two user messages stay verbatim outside the summary, each only if its estimate is at most 2,048 tokens:

- The first user turn, kept ahead of the summary. A larger first turn is only summarized.
- The latest user message, restated after the summary when it would otherwise fall outside the recent tail. This keeps the instruction for the current turn, when compaction runs in the middle of a long turn.

If those messages are the only history left to remove, they are summarized too.

### Prompt cache reuse

The session-model summary request resends the conversation as the session model last saw it, with the same system prompt, messages, tool definitions, reasoning level, service tier, and prompt cache key, then adds one user message asking for the summary. The provider has already cached most of that prefix, so the request is billed mostly as cache reads. Its usage is recorded with purpose `compaction`, including cache reads, so it shows up in `/spend` and `/info`.

That request resends old tool results in full, even when [elision](#tool-result-elision) stubbed them, because stubs would change the cached prefix. The instruction appended after that history names the span compaction will delete, so the model does not summarize the whole conversation or skip the turns that are about to disappear. Rho renders the history as one transcript instead, with elided stubs and no service tier, when:

- the full request would not leave room for the summary in the model's window
- the provider rejects it, for example as too large
- compaction is recovering from a context overflow
- the model calls a tool instead of answering, which Rho never executes
- the reply has no summary text

Whether the cache hits depends on the provider's caching rules, such as minimum prefix size, cache lifetime, and whether it caches at all.

### Quiet sessions

A lead or orchestrator often waits longer than its provider keeps the prompt cache, and then the whole conversation is written to the cache again. Rho compacts such a session about 30 seconds before the cache runs out, while the summary can still read the conversation from it. An agent asks for this with `compact_when_quiet: true` in [its file](/subagents/definition-schema), as the built-in `lead` and `orchestrator` do.

It happens only when:

- `auto_compact` is on
- the daemon runs turns of its own in the session, as for one opened in the TUI or started by another session as an orchestrator
- Rho knows the provider's cache lifetime, and it is 30 minutes or more: `openai`, `cliproxyapi`, or a custom host that [declares it](/providers/openai-compatible#prompt-cache-lifetime)
- the model's prices are known, and the summary costs less than writing the conversation to the cache again
- no turn runs, no result waits for one, and no process keeps the cache warm

Work the session waits for, such as a session it started or an answer to its question, doesn't hold it back: the result reaches the session after the compaction. A prompt you send while the summary is written waits for it. The session starts over from a full summary, as after `/handoff`, and moves to its agent's [current instructions](#updated-instructions).

This is no activity of the session: it keeps its place in session lists, and `rho -c` still opens the one you used last. Time the machine is asleep counts, so a laptop that wakes after the cache ran out compacts nothing.

### Summarizer model

Set a model for the `compaction` internal agent to write summaries on a cheaper model. Run `/agents`, select `compaction`, and pick a model, or edit config. Model aliases work here.

```toml
[internal_agents.compaction]
provider = "openai"
model = "gpt-5.6-luna"
auth = "api-key"
reasoning = "low" # optional; defaults to low
```

A different model cannot reuse the session's prompt cache, so it always gets the rendered transcript and does not inherit the session's service tier. A smaller model may also drop more detail from the summary. If the summarizer fails, for example because its credentials are missing, its window is too small, or it returns no summary, Rho logs a warning and tries the cached session-history request, then the transcript. A failed summarizer does not cost more than compaction with no summarizer, when the session-history request fits. **Use conversation model** removes the override, and compaction goes back to the session model at the session's reasoning level. In the interactive TUI, changes apply when the session is next idle. Other hosts pick them up on the next start.

Native compaction ignores this setting.

## Which compactor runs

For `openai-codex` and API-key `openai`, Rho prefers OpenAI server-side compaction. API-key `openai` calls `POST /responses/compact`. `openai-codex` sends a normal streaming `POST /responses` ending with a `compaction_trigger` item, because the Codex backend no longer serves `/responses/compact`. That path returns only the encrypted compaction item, so Rho keeps system prompts and the newest user messages (up to about 64k tokens) itself. Both use the Responses API so the encrypted artifact stays replayable. The threshold still decides when auto compaction runs. `compact_target_percent` applies only if that path falls back to text-summary compaction. Catalog gateways that reuse the Responses shape, such as `opencode-go`, do not serve that endpoint, so they go straight to text-summary compaction.

SpaceXSI has its own server-side compact path. See [SpaceXSI](/providers/xai).

## Manual compact

`/compact <instructions>` passes the instructions to the summarizer as preservation guidance alongside the summary prompt. Because server-side compaction cannot take guidance, a request with instructions skips it and goes straight to text-summary compaction. If tool-result elision alone reaches the target, nothing is summarized and the instructions go unused.

`/compact` ignores `compact_target_percent` when that target would keep everything. The retained tail is capped at half the current estimated context, so an explicit request can remove history even on a large-window model that has not hit the auto threshold. Interactive pre-prompt auto-compaction uses this same task and cap. Automatic compaction between SDK provider steps uses the configured window target. An unchanged compactor result preserves a still-valid provider baseline instead of dropping the count back to the local estimate.

Auto compaction changes only future model context. Session files stay append-only. They keep the original transcript, then append a replacement-history entry used for resume. It is not a privacy or deletion feature. See [Sessions](/sessions#compaction-and-transcript-history).

Model metadata supplies the window when available. Override it in `~/.rho/models.toml`. See [Local model metadata](/configuration#local-model-metadata).
