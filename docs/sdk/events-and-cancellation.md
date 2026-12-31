---
title: SDK events, retries, cancellation, drop, and shutdown
---

This page defines the implemented behavioral contract hosts should rely on. It also documents a [known limitation](#known-limitations) around terminal-event delivery on non-cooperative exits. Always treat `Run::outcome` as authoritative.

## Event ordering and buffering

Each run owns one bounded multi-producer/single-consumer event channel. Capacity defaults to 64 and can be configured to another nonzero value with `RhoBuilder::event_capacity`.

Events for a run are observed in the order the runtime sends them. A normal stream begins with `Started`, then emits step, provider, tool, host-input, usage, and compaction facts as they occur. Rendering is a host concern; events are not terminal-formatted lines.

When the channel is full, runtime event production waits. This bounded backpressure prevents an unbounded queue but means a host that stops consuming can pause provider/tool orchestration. A host can call `Run::outcome` without manually draining all events because `outcome` drains unread events while waiting for the worker.

Hosts must match `RunEvent` with a wildcard because it is non-exhaustive. Delta chunk boundaries are not stable. Concatenate text only for display; use the terminal `RunOutcome` as authoritative final content.

## Lifecycle sequence

Hosts with background input can opt into [runtime boundary inputs](/sdk/boundary-inputs).
The runtime waits for their collector before provider steps and before committing
an end-turn response. `BoundaryInputApplied` is internal context, not human steering.
This does not delay or retract text already streamed to the screen.

A cooperative run emits ordered facts, then one terminal event when delivery
succeeds. Always treat `Run::outcome` as authoritative.

```mermaid
sequenceDiagram
    participant Host
    participant Run
    participant Provider
    participant Tool
    Run-->>Host: Started
    loop Each model step
        Run-->>Host: StepStarted
        Run->>Provider: request
        Provider-->>Run: deltas
        Run-->>Host: provider and usage events
        opt Tool calls
            Run-->>Host: ToolProposed
            Run->>Tool: execute
            Run-->>Host: ToolStarted / ToolUpdated / ToolFinished
        end
    end
    Run-->>Host: Completed or Cancelled or Failed
```

### Ordering rules

1. `Started` is first and includes the starting revision.
2. Each provider loop emits `StepStarted` before that step's provider activity. `StepStarted.context_estimate` is the `ContextEstimate` for that step's request history, request-only context, and tool schemas: `tokens()` is calibrated against the latest applicable provider report and `estimated_tokens()` stays provider-neutral. Hosts should treat it as a display estimate and replace it when `UsageUpdated` reports provider input.
3. Provider deltas, tool-call assembly, usage, activity, and context updates retain source arrival order.
4. A complete tool call emits `ToolProposed` before execution.
5. An available tool emits `ToolStarted`, zero or more `ToolUpdated`, then exactly one `ToolFinished`.
6. An unavailable tool emits `ToolFinished` with `Unavailable` and no `ToolStarted`.
7. An honoured async call emits `ToolStarted` with `execution: ToolExecution::Detached`. The loop continues; `ToolFinished` for that id may arrive after later `StepStarted` events. Hosts should keep the card alive until `ToolFinished`.
8. Calls in one model response may overlap. All `ToolProposed` events keep model order, while start, update, host-input, detach, and finish events from different calls may interleave.
9. Every per-call event and host-input request carries its `ToolCallId`. Within one available call, `ToolStarted` precedes all `ToolUpdated` events and one `ToolFinished` ends the call.
10. Sync calls in one model response still enter provider and persisted history in model order. Async results enter history in completion order and may be non-adjacent to the original call.
11. Automatic compaction emits `CompactionStarted` before calling the compactor and `CompactionCompleted` only after committing replacement history. Once committed, cancellation does not suppress that completion event, including under channel backpressure. Hosts must keep consuming events or await `Run::outcome` so the bounded channel can drain. Dropping the run or its receiver still ends delivery. While async jobs are pending, automatic compaction and overflow recovery rewrite only the history before the earliest pending tool call. That call and everything after it stay verbatim, so late results still pair with their calls. Compaction is skipped when nothing new sits before that call: it is in the first model reply, or that prefix was already compacted while the same jobs ran.
12. When a provider rejects a request with `ProviderErrorKind::ContextOverflow` and the runtime has an automatic compaction policy, the runtime emits `ProviderStreamReset` with reason `ContextOverflow`, then compaction events with trigger `CompactionTrigger::ContextOverflow`. If compaction reduced the estimated context, it retries the request once. This happens at most once per model step. Recovery is skipped after the provider accepted mid-turn steering, and while pending async jobs block compaction as described above. A second overflow, an unchanged compaction, or a runtime without an automatic policy fails the run with the original provider error. If the compactor fails, after any [retries](#retry-contract), the run also fails with the original provider error, unless the compactor failed with a permanent `ProviderError`, such as a content filter's stop: then it fails with that one, which says why no room could be made.
13. A run that reaches a normal cooperative terminal path emits one of `Completed`, `Cancelled`, or `Failed`.

### Terminal authority

A terminal event describes the worker result, but `Run::outcome` remains the authoritative typed result channel. `Completed` contains the same successful outcome. Cancellation returns `Error::Cancelled`. Failure returns the typed `Error`; the event contains sanitized text and retryability for observation. `Run::outcome` is cancel-safe: dropping its future before it resolves, such as when a timeout wins a `select!`, leaves the run in place for a later call. Once the outcome has been returned, further calls return `Error::RunFinished`.

One coordinator consumes run commands for the whole tool batch. It queues concurrent host-input requests by ID, rejects any ID reused within the batch, and keeps the session in `WaitingForHostInput` while any request remains. Steering accepted during a batch crosses into history only after every result slot closes.

The implementation does not guarantee a terminal event for every worker exit; see [known limitations](#known-limitations). Run drop/abort, task panic, failed terminal delivery, and some cancellation or persistence-error races around nonterminal event emission can close the channel without `Completed`, `Cancelled`, or `Failed`. Hosts must treat end-of-stream as "inspect `Run::outcome`," not infer success.

## Model-call performance metrics

`ModelCallCompleted.metrics.output_tokens` keeps the provider's aggregate output
total. `ModelCallCompleted.metrics.generation_output_tokens` is the
generation-window numerator when the provider reported a usable breakdown:
`Reported(n)` is the count that matches generation time, `Unavailable` means
the host must not fall back to aggregate output (for example hidden reasoning
without a token split), and `None` means the host may fall back to
`output_tokens`.

This does not change usage or billing. `UsageUpdated.usage.output_tokens`,
`ModelCallCompleted.metrics.output_tokens`, and
`RunOutcome::usage().output_tokens` all keep the provider's full output total,
including billable reasoning tokens. Providers emit
`ModelEvent::GenerationOutputTokens` on the stream; the runtime consumes that
event internally and never lowers it to a `RunEvent` or persists it.


## Host input and steering

`Run::steer` sends an additional user input to the active run and waits until the worker accepts it. Accepted steering is incorporated at a model-step boundary. It does not mutate completed history independently.

`Run::steer_retractable` is the same acceptance path but returns a `SteeringId`. While the input is still staged (provider streaming or tools running), the host may call `Run::retract_steering`. The runtime decides the race atomically and returns `SteeringRetraction::Retracted`, `Delivered`, `AlreadyApplied`, or `NotFound`. Prefer retractable steering when the UI lets users pull back queued steer text.

Providers that read the steering port on `ProviderTurnContext` in `ModelProvider::send_turn_stream` may claim a staged steer while the current turn is still streaming. `RunEvent::SteeringDelivered` means the backend acknowledged that input inside the current model turn. `RunEvent::SteeringApplied` still fires when the same id crosses into conversation history. The default provider method drops the steering port, as should any provider that cannot steer, so those steers apply only at the boundary and never emit `SteeringDelivered`.

Retracting a steer that the provider already claimed or delivered mid-turn returns `Delivered`: the backend owns it, and it still crosses into history at the next boundary. When the run fails or is cancelled first, it crosses then: `SteeringApplied` comes before the terminal event, and the input follows what streamed of the unfinished response. Steering that was only staged is dropped with the run. `AlreadyApplied` means the input is already in conversation history.

`ToolHostInputRequested` moves the session into `WaitingForHostInput` and includes the owning tool call ID. The legacy `HostInputRequested` variant remains available for source compatibility. `Run::respond` validates a response and delivers it to a matching pending request exactly once. When no requests remain, the session returns to running. A response can fail because the ID is unknown, the shape is invalid, the requester was dropped, or the run no longer accepts commands (`Error::RunFinished`).

## Retry contract

The core runtime retries a model turn when either of these conditions occurs:

- The normalized assistant response is malformed. It is retried once, without a wait.
- The provider returns a `ProviderError` classified as retryable. The wait before each retry doubles from 1 second and is capped at 5 minutes. When the provider supplies `Retry-After`, the runtime waits the greater of that hint and the doubling delay, under the same cap.

`RhoBuilder::provider_max_retries` sets how many retries one model turn makes after its first request. It defaults to `DEFAULT_PROVIDER_MAX_RETRIES`, 9, whose waits add up to about 8.5 minutes; `0` never retries, so set it low for work that must fail fast. Malformed responses and retryable provider failures share that budget. Permanent provider failures are returned immediately. Cancellation interrupts both an active request and a retry delay, and the run keeps accepting steering and reporting its async jobs during the delay.

Opt-in background compaction reserves the last retry for foreground recovery on the current history. With retries disabled, a retryable failure during preparation still allows one required attempt at the threshold.

A blocking automatic compaction, and the one that recovers from a context overflow, gets the same retries under a budget of its own: when the `Compactor` fails with a retryable `Error::Provider`, the runtime waits and calls it again with the same request. Any other compactor error is final. `Session::compact` calls the compactor once.

When a retryable failure is about to be retried, the runtime emits `ProviderRetryScheduled { retry, max_retries, wait }`, with the actual wait, and then the `ProviderStreamReset` for the same failure. Show it, since a wait of minutes otherwise looks like a hang. A foreground compaction retry emits only `ProviderRetryScheduled`, between `CompactionStarted` and `CompactionCompleted`: it streamed nothing, so there is no attempt to discard. Opt-in background preparation and its retries emit no run events. The run that switches to the summary receives `CompactionCompleted`, even if it never had to wait and received no `CompactionStarted`. `NEXT_MAJOR(rho-sdk): move retry, max_retries and wait into ProviderStreamResetReason::RetryableFailure and send RunEvent::ProviderRetryScheduled for compactions alone.`

Before retrying, the runtime emits `ProviderStreamReset` with a structured reason. Retryable provider failures use `RetryableFailure { kind, retry_after }`, where `retry_after` is `Some` only when the provider supplied a nonzero wait. Any text, reasoning, or tool-call deltas emitted since the preceding model-step boundary belong to the abandoned attempt. Hosts rendering live output must discard that attempt before rendering subsequent deltas. Usage reported by the abandoned attempt remains billable and is recorded as a separate physical request; hosts should retain it when presenting cumulative usage. The terminal `RunOutcome` contains usage from the successful response. The Rho TUI and headless reporter handle the reset. Rate-limit failures include a `/limits` pointer in the sanitized error message so hosts can direct users to usage windows.

Retryable physical provider request failures emit typed `ProviderRequestRetry`. Provider-native web search emits typed `WebSearch { detail }`. Other provider-native hosted tools (for example SpaceXSI `x_search` and `image_generation`) emit typed `ModelEvent::HostedToolActivity { name, detail }` and lower to `RunEvent::HostedToolActivity { name, detail }`.

Automatic retries repeat the model request with the same immutable history. They do not rerun tools completed by earlier model turns, but they can repeat provider-side work and incur usage for every attempt. Hosts should use recorded physical-request usage for billing and auditing rather than assuming one provider request per model turn.

Tool-reported failures are returned to the model as tool results, so they can lead to another model step without being an SDK transport retry. The model loop ends with a permanent invalid-response error when it exceeds the configured step count.

## Cancellation contract

`Run::cancel` and `Run::cancellation_handle` request cooperative cancellation. Token clones shared with providers, tools, host input, approvals, and automatic compaction observe the same idempotent state. Cancelling one token clone cancels the run; merely dropping a token clone does not. An approval whose answer the call has not yet seen when the run is cancelled ends as a cancellation (`AuthorizationDenialKind::Cancelled`), also when the host answers it afterward, as a host withdrawing the cancelled run's approvals may with a denial: the call is interrupted, not denied. The same holds for an async tool's start.

The runtime races cancellation against provider work, tool work, authorization, compaction, host-input waits, and event sends. Extension implementations must still stop and clean up any child resources they create when their future is dropped or token is cancelled.

When cancellation reaches the cooperative cancellation completion path:

- the runtime stops new model/tool work
- recoverable candidate history is committed
- partial provider output may become `AbortedAssistant`
- raw reasoning is discarded
- the revision increments
- `Cancelled { revision }` is emitted when delivery succeeds
- `Run::outcome` returns `Error::Cancelled`

Cooperative terminal failures (for example a permanent provider/SSE error after retries are exhausted) use the same history commit path:

- recoverable candidate history is committed
- partial provider output may become `AbortedAssistant`
- the revision increments
- `Failed { message, retryability, revision }` is emitted when delivery succeeds
- `Run::outcome` returns the typed error

Event-consumer interrupts still leave uncommitted candidate history uninstalled; see [Persistence and event-consumer failures](#persistence-and-event-consumer-failures).

Cancellation can race with event delivery or other failing work; see [known limitations](#known-limitations). In those cases, `Run::outcome` can still report cancellation or interruption without a cancellation commit or terminal event.

Cancellation is not rollback. A tool or remote provider may have completed an external side effect before observing cancellation. During a tool batch, cancellation preserves already completed result slots and writes a deterministic interrupted result for every unresolved call, including calls cancelled during preparation or queued behind pending async jobs. Calls already added to history receive these results even if they never enter the synchronous scheduler, so the next prompt does not replay unanswered tool calls. Pending async jobs are cancelled the same way before every cooperative terminal commit (`Cancelled`, `Failed`, and `MaxSteps`). Design tools for idempotency and record enough operation identity for reconciliation.

## Drop contract

Dropping an unfinished `Run` requests cancellation and aborts its worker task. The worker guard unregisters the run and returns the session to idle when task destruction completes. Because abortion can prevent the cooperative cancellation commit, run drop does not promise an `AbortedAssistant`, a revision increment, a terminal event, or persistence of partial output. No consumer remains to observe events after the run handle is dropped.

Dropping `Session` or one `Rho` clone does not shut down work still owned by other clones. Dropping the runtime handle is a safe memory/resource fallback, not coordinated application shutdown. Host-owned tasks launched outside the SDK are the host's responsibility.

## Persistence and event-consumer failures

A failure to send a nonterminal event because the consumer is gone interrupts the run. Uncommitted candidate history is not installed. A compaction that already committed remains installed. Events are observational and are not a durable audit log. If events must survive process failure, the host must persist them with its own sequence, transaction, retention, and redaction policy.

The SDK does not automatically persist after each event or commit. See [persistence atomicity](/sdk/sessions-and-persistence#store-and-atomicity-responsibilities).

## Shutdown contract

`Rho::shutdown` is synchronous and idempotent:

- the first call marks the shared runtime lifecycle shut down
- it requests cancellation on all currently registered runs and compactions
- it reports how many runs were registered at that moment
- later calls return a zero/default outcome
- new sessions and runs are rejected with `RuntimeShutdown`
- clones share the same shutdown state

Shutdown requests cancellation but does not asynchronously join every extension-owned child resource. Continue draining owned runs or wait on their outcomes as appropriate, and separately close provider clients, durable stores, process supervisors, and telemetry exporters owned by the host.

## Session state visibility

`SessionState` exposes `Idle`, `Running`, `WaitingForHostInput`, `Cancelling`, `Completed`, and `Failed`. `Completed` and `Failed` remain observable after the worker exits; a later run may transition either terminal state back to `Running`. Cancelled runs return to `Idle` after cleanup. These values are lifecycle observations, not a lock token. Use run outcomes and revisions for durable decisions rather than polling state for event reconstruction.

## Known limitations

The runtime does not guarantee delivery of exactly one terminal event (`Completed`, `Cancelled`, or `Failed`) for every run. This remains part of the public contract until a future release documents a deliberate change.

- Dropping an unfinished `Run` aborts its worker task without sending a terminal event onto the channel.
- The worker task is not panic-guarded; a panic inside run execution surfaces to `Run::outcome` as `Error::Interrupted` from a `JoinError`, with no corresponding event.
- Terminal event delivery at the normal completion/failure/cancellation sites is best-effort: if the consumer or channel is gone, the send is silently dropped.

No shipped test asserts "exactly one terminal event" across drop, abort, or panic paths; existing tests only cover the ordinary success and cancellation streams.

Hosts must not rely on stream end-of-file to infer a run's result. Always call `Run::outcome` (or check `Session::history`/`SessionState` after a run ends) for the authoritative outcome, and do not treat a missing terminal event as evidence of success or failure. Any future guarantee will be called out in the [changelog](/sdk/changelog) as a behavioral change, not a silent patch.
