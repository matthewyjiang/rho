//! Exact-match streaming prompt table for matrix mode.

use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use rho_sdk::{
    model::{ContentBlock, ModelEvent, ModelRequest, ModelResponse, ModelStopReason, ToolCall},
    provider::ProviderEventSender,
    ProviderError, ProviderErrorKind, Retryability,
};

use super::{
    completed, completed_tool_call, fixture_sleep, tool_result, AGENTS_LIST_CALL_ID,
    ANTIGRAVITY_AGENT_CALL_ID, BACKGROUND_AGENT_CALL_ID, BACKGROUND_CLAUDE_AGENT_CALL_ID,
    BACKGROUND_QUESTIONNAIRE_AGENT_CALL_ID, CLAUDE_AGENT_CALL_ID, CLAUDE_AGENT_ERROR_CALL_ID,
    CONCURRENT_FAST_CALL_ID, CONCURRENT_SLOW_CALL_ID, HOVER_TOOL_CALL_ID, LONG_APPROVAL_CALL_ID,
    PROCESS_RAIL_CALL_ID, PROGRESS_CALL_ID, QUESTIONNAIRE_CALL_ID, SUBAGENT_RAIL_AGENT_CALL_ID,
    TOOL_CALL_ID,
};

pub(super) async fn intercept(
    prompt: &str,
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Option<Result<ModelResponse, ProviderError>> {
    match prompt {
        "fixture slow stream" => {
            if let Err(error) = fixture_sleep(&request.cancellation, Duration::from_secs(4)).await {
                return Some(Err(error));
            }
            Some(completed("assistant stream part one part two"))
        }
        "fixture stream" => Some(stream_reasoning(request, events).await),
        "fixture interleaved reasoning" => Some(stream_interleaved_reasoning(events).await),
        "fixture markdown headings" => Some(stream_markdown_headings(request, events).await),
        // Stable prose must stay drawn while later emphasis markers complete.
        "fixture markdown emphasis stream" => Some(stream_markdown_emphasis(request, events).await),
        "fixture mermaid flowchart" => Some(stream_mermaid(request, events).await),
        "fixture approval long" if tool_result(request, LONG_APPROVAL_CALL_ID).is_none() => {
            Some(approval_long())
        }
        "fixture tool" if tool_result(request, TOOL_CALL_ID).is_none() => {
            Some(stream_write_tool(request, events).await)
        }
        // Long write body so the collapsed card truncates and becomes
        // click-toggleable; used by the tool-card hover lift scenario.
        "fixture hover tool" if tool_result(request, HOVER_TOOL_CALL_ID).is_none() => {
            Some(hover_tool())
        }
        "fixture questionnaire" if tool_result(request, QUESTIONNAIRE_CALL_ID).is_none() => {
            Some(questionnaire_call())
        }
        "fixture questionnaire timeout"
            if tool_result(request, QUESTIONNAIRE_CALL_ID).is_none() =>
        {
            Some(completed_tool_call(
                QUESTIONNAIRE_CALL_ID,
                "questionnaire",
                serde_json::json!({
                    "title": "Fallback questionnaire",
                    "questions": [{"id":"color", "question":"Choose a fallback color", "type":"choice", "choices":["red","blue"], "default":"red", "allow_other":true, "if_unanswered":"blue"}],
                    "assumption": "Continue with blue instead of the red preselection"
                }),
            ))
        }
        "fixture concurrent progress"
            if tool_result(request, CONCURRENT_SLOW_CALL_ID).is_none()
                && tool_result(request, CONCURRENT_FAST_CALL_ID).is_none() =>
        {
            Some(concurrent_progress())
        }
        "fixture progress tool" if tool_result(request, PROGRESS_CALL_ID).is_none() => {
            Some(stream_progress_tool(request, events).await)
        }
        "fixture process rail" if tool_result(request, PROCESS_RAIL_CALL_ID).is_none() => {
            Some(completed_tool_call(
                PROCESS_RAIL_CALL_ID,
                "process",
                serde_json::json!({
                    "action": "start",
                    "command": "sleep 60",
                }),
            ))
        }
        "fixture subagent rail" if tool_result(request, SUBAGENT_RAIL_AGENT_CALL_ID).is_none() => {
            Some(completed_tool_call(
                SUBAGENT_RAIL_AGENT_CALL_ID,
                "agent",
                serde_json::json!({
                    "agent_id": "worker",
                    "prompt": "fixture delay",
                }),
            ))
        }
        "fixture background agent" if tool_result(request, BACKGROUND_AGENT_CALL_ID).is_none() => {
            Some(stream_background_agent(request, events).await)
        }
        "fixture claude agent" if tool_result(request, CLAUDE_AGENT_CALL_ID).is_none() => {
            // Delegation into a runtime: claude-cli agent definition.
            // The PTY E2E installs that definition and a fake `claude` on PATH.
            Some(completed_tool_call(
                CLAUDE_AGENT_CALL_ID,
                "agent",
                serde_json::json!({
                    "agent_id": "claude-planner",
                    "prompt": "Say hello in one short sentence.",
                }),
            ))
        }
        "fixture background claude agent"
            if tool_result(request, BACKGROUND_CLAUDE_AGENT_CALL_ID).is_none() =>
        {
            // Terminal cost lands through automatic completion delivery.
            Some(completed_tool_call(
                BACKGROUND_CLAUDE_AGENT_CALL_ID,
                "agent",
                serde_json::json!({
                    "agent_id": "claude-planner",
                    "prompt": "Say hello in one short sentence.",
                }),
            ))
        }
        "fixture antigravity agent"
            if tool_result(request, ANTIGRAVITY_AGENT_CALL_ID).is_none() =>
        {
            // Delegation into a runtime: antigravity agent. The PTY E2E installs
            // the definition and an `agy` shim running the
            // scripted ACP agent.
            Some(completed_tool_call(
                ANTIGRAVITY_AGENT_CALL_ID,
                "agent",
                serde_json::json!({
                    "agent_id": "antigravity-worker",
                    "prompt": "Run the tests and report.",
                }),
            ))
        }
        "fixture antigravity agent in worktree"
            if tool_result(request, ANTIGRAVITY_AGENT_CALL_ID).is_none() =>
        {
            // The same delegation, asking for a worktree of its own; the PTY
            // E2E makes the workspace a git repository first.
            Some(completed_tool_call(
                ANTIGRAVITY_AGENT_CALL_ID,
                "agent",
                serde_json::json!({
                    "agent_id": "antigravity-worker",
                    "prompt": "Run the tests and report.",
                    "worktree": true,
                }),
            ))
        }
        "fixture claude agent error"
            if tool_result(request, CLAUDE_AGENT_ERROR_CALL_ID).is_none() =>
        {
            Some(completed_tool_call(
                CLAUDE_AGENT_ERROR_CALL_ID,
                "agent",
                serde_json::json!({
                    "agent_id": "claude-planner",
                    "prompt": "Force a deterministic Claude error path.",
                }),
            ))
        }
        "fixture background questionnaire"
            if tool_result(request, BACKGROUND_QUESTIONNAIRE_AGENT_CALL_ID).is_none() =>
        {
            // Clear before spawning: the PTY may release as soon as the child
            // opens its questionnaire, even before the parent resumes here.
            if let Err(error) =
                super::release::consume_release(".rho-fixture-release-questionnaire-parent")
            {
                return Some(Err(error));
            }
            Some(completed_tool_call(
                BACKGROUND_QUESTIONNAIRE_AGENT_CALL_ID,
                "agent",
                serde_json::json!({
                    "agent_id": "worker",
                    "prompt": "fixture child questionnaire",
                }),
            ))
        }
        // The parent's turn ends at once; the child asks only once released.
        "fixture late background questionnaire"
            if tool_result(request, BACKGROUND_QUESTIONNAIRE_AGENT_CALL_ID).is_none() =>
        {
            Some(completed_tool_call(
                BACKGROUND_QUESTIONNAIRE_AGENT_CALL_ID,
                "agent",
                serde_json::json!({
                    "agent_id": "worker",
                    "prompt": "fixture gated child questionnaire",
                }),
            ))
        }
        "fixture child questionnaire"
        | "fixture delayed child questionnaire"
        | "fixture gated child questionnaire"
            if tool_result(request, QUESTIONNAIRE_CALL_ID).is_none() =>
        {
            Some(child_questionnaire(prompt, request).await)
        }
        "fixture agents list" if tool_result(request, AGENTS_LIST_CALL_ID).is_none() => {
            Some(completed_tool_call(
                AGENTS_LIST_CALL_ID,
                "agents",
                serde_json::json!({"action": "list"}),
            ))
        }
        "fixture steering" => Some(stream_steering(request, events).await),
        "fixture long steering" => Some(stream_long_steering(request, events).await),
        "fixture delay" => Some(stream_delay(request, events).await),
        "fixture gated reply" => Some(stream_gated_reply(request, events).await),
        "fixture input flood" => Some(stream_input_flood(request, events).await),
        "fixture checkpointed input flood" => {
            Some(stream_checkpointed_input_flood(request, events).await)
        }
        "fixture scroll checkpoint" => Some(stream_scroll_checkpoint(request, events).await),
        "fixture stream failure" => Some(stream_failure(request, events).await),
        "fixture token limit" => {
            Some(stopped_early("reply cut at the limit", ModelStopReason::MaxTokens, events).await)
        }
        "fixture refusal" => {
            Some(stopped_early("reply that declines", ModelStopReason::Refusal, events).await)
        }
        "fixture web search" => Some(stream_web_search(events).await),
        "fixture provider diagnostic" => Some(Err(ProviderError::new(
            ProviderErrorKind::Other,
            "deterministic provider failure with a diagnostic",
            Retryability::Permanent,
        )
        .with_diagnostic("fixture diagnostic detail"))),
        "fixture provider retry" => Some(provider_retry(request, events).await),
        "fixture provider outage" => Some(provider_outage(events).await),
        "fixture bulk one" | "fixture bulk two" => Some(stream_bulk(prompt, events).await),
        _ => None,
    }
}

async fn stream_reasoning(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    events
        .send(ModelEvent::ReasoningDelta(
            "deterministic reasoning phase one\n".into(),
        ))
        .await?;
    fixture_sleep(&request.cancellation, Duration::from_millis(250)).await?;
    events
        .send(ModelEvent::ReasoningDelta(
            "deterministic reasoning phase two\n".into(),
        ))
        .await?;
    events
        .send(ModelEvent::OutputDelta("assistant stream part one ".into()))
        .await?;
    fixture_sleep(&request.cancellation, Duration::from_millis(350)).await?;
    events
        .send(ModelEvent::OutputDelta("part two".into()))
        .await?;
    completed("assistant stream part one part two")
}

async fn stream_interleaved_reasoning(
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    for event in [
        ModelEvent::OutputDelta("assistant before reasoning\n".into()),
        ModelEvent::ReasoningDelta("deterministic reasoning phase one\n".into()),
        ModelEvent::ReasoningDelta("deterministic reasoning phase two\n".into()),
        ModelEvent::OutputDelta("assistant after reasoning".into()),
    ] {
        events.send(event).await?;
    }
    completed("assistant before reasoning\nassistant after reasoning")
}

async fn stream_markdown_headings(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    stream_paused_deltas(
        request,
        events,
        [
            ("# Level one\n## Lev", 40),
            ("el two\n### Level three\n", 40),
            ("#### Level four\n##### Lev", 40),
            ("el five\n###### Level six", 40),
        ],
    )
    .await
}

async fn stream_markdown_emphasis(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    // Each checkpoint stays visible until the PTY acknowledges it. In
    // particular, closing emphasis wraps to a partial last row at 100 columns;
    // the next delta must fill that row rather than prematurely commit it.
    const RELEASE_MARKER: &str = ".rho-fixture-release-markdown";
    super::release::consume_release(RELEASE_MARKER)?;
    let mut response = String::new();
    for delta in [
        "Stable prose ALPHA remains drawn ",
        "while **hold",
        "ing closes** and additional ordinary words extend this paragraph beyond its first terminal row PARTIAL",
        " FILLS this same row BETA.",
    ] {
        events.send(ModelEvent::OutputDelta(delta.into())).await?;
        response.push_str(delta);
        super::release::wait_for_release_or_cancel(RELEASE_MARKER, &request.cancellation).await?;
    }
    let ending = "\n\nMarkdown stream complete";
    events.send(ModelEvent::OutputDelta(ending.into())).await?;
    response.push_str(ending);
    completed(response)
}

async fn stream_mermaid(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    // Released by rho-tui-pty/src/scenarios/mermaid.rs only after live art
    // is visible. Clear stale releases before publishing any diagram output.
    const RELEASE_MARKER: &str = ".rho-fixture-release-mermaid";
    super::release::consume_release(RELEASE_MARKER)?;
    let mut response = String::new();
    for delta in [
        "```mermaid\nflowchart LR\n",
        "  P1[\"Phase 1: retention sweep\"] --> P2[\"Phase 2: parent link on disk\"]\n",
        "  P2 --> P3[\"Phase 3: session delete API + CLI\"]\n",
        "  P3 --> P4[\"Phase 4: TUI delete in resume picker\"]\n",
        "  P3 --> P5[\"Phase 5: nest runs under session\"]\n",
    ] {
        events.send(ModelEvent::OutputDelta(delta.into())).await?;
        response.push_str(delta);
    }
    super::release::wait_for_release_or_cancel(RELEASE_MARKER, &request.cancellation).await?;
    let ending = "```\ndiagram delivered";
    events.send(ModelEvent::OutputDelta(ending.into())).await?;
    response.push_str(ending);
    completed(response)
}

async fn stream_paused_deltas<const N: usize>(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
    deltas: [(&str, u64); N],
) -> Result<ModelResponse, ProviderError> {
    let mut response = String::new();
    for (delta, pause_ms) in deltas {
        events.send(ModelEvent::OutputDelta(delta.into())).await?;
        response.push_str(delta);
        fixture_sleep(&request.cancellation, Duration::from_millis(pause_ms)).await?;
    }
    completed(response)
}

fn approval_long() -> Result<ModelResponse, ProviderError> {
    // Prefix stays long enough that common PTY widths bury the suffix
    // below the first approval detail page under command-first layout.
    let mut command = String::from("printf 'reviewing harmless fixture'; printf '");
    for index in 1..=40 {
        command.push_str(&format!("segment-{index:02} "));
    }
    command.push_str("'; echo DANGEROUS_SUFFIX_INSPECTABLE");
    completed_tool_call(
        LONG_APPROVAL_CALL_ID,
        "bash",
        serde_json::json!({ "command": command }),
    )
}

async fn stream_write_tool(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    let arguments = serde_json::json!({
        "path": ".rho-tui-fixture-output.txt",
        "content": "deterministic tool output\n",
    });
    events
        .send(ModelEvent::ToolCallDelta {
            index: 0,
            id: Some(TOOL_CALL_ID.into()),
            name: Some("write".into()),
            arguments: "{\"path\":\".rho-tui-fixture-output.txt\",".into(),
        })
        .await?;
    fixture_sleep(&request.cancellation, Duration::from_millis(300)).await?;
    events
        .send(ModelEvent::ToolCallDelta {
            index: 0,
            id: None,
            name: None,
            arguments: "\"content\":\"deterministic tool output\\n\"}".into(),
        })
        .await?;
    completed_tool_call(TOOL_CALL_ID, "write", arguments)
}

fn hover_tool() -> Result<ModelResponse, ProviderError> {
    let content = (1..=40)
        .map(|line| format!("hover fixture line {line:02}\n"))
        .collect::<String>();
    let arguments = serde_json::json!({
        "path": ".rho-tui-fixture-hover.txt",
        "content": content,
    });
    completed_tool_call(HOVER_TOOL_CALL_ID, "write", arguments)
}

fn questionnaire_call() -> Result<ModelResponse, ProviderError> {
    completed_tool_call(
        QUESTIONNAIRE_CALL_ID,
        "questionnaire",
        serde_json::json!({
            "title": "Deterministic questionnaire",
            "reason": "Validate exactly-once host input delivery.",
            "questions": [{
                "id": "color",
                "question": "Choose one color",
                "type": "choice",
                "choices": [
                    {
                        "label": "red",
                        "description": "A warm primary color"
                    },
                    {
                        "label": "blue",
                        "description": "A cool primary color"
                    }
                ],
                "default": "red",
                "required": true,
            }],
        }),
    )
}

fn concurrent_progress() -> Result<ModelResponse, ProviderError> {
    Ok(ModelResponse::Assistant(vec![
        ContentBlock::ToolCall(ToolCall::new(
            CONCURRENT_SLOW_CALL_ID.into(),
            "tui_fixture_progress".into(),
            serde_json::json!({"label": "slow fixture", "delay_ms": 2500}),
        )),
        ContentBlock::ToolCall(ToolCall::new(
            CONCURRENT_FAST_CALL_ID.into(),
            "tui_fixture_progress".into(),
            serde_json::json!({"label": "fast fixture", "delay_ms": 200}),
        )),
    ]))
}

async fn stream_progress_tool(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    events
        .send(ModelEvent::ToolCallDelta {
            index: 0,
            id: Some(PROGRESS_CALL_ID.into()),
            name: Some("tui_fixture_progress".into()),
            arguments: "{}".into(),
        })
        .await?;
    fixture_sleep(&request.cancellation, Duration::from_millis(500)).await?;
    completed_tool_call(
        PROGRESS_CALL_ID,
        "tui_fixture_progress",
        serde_json::json!({}),
    )
}

async fn stream_background_agent(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    events
        .send(ModelEvent::ToolCallDelta {
            index: 0,
            id: Some(BACKGROUND_AGENT_CALL_ID.into()),
            name: Some("agent".into()),
            arguments: r#"{"agent_id":"wor"#.into(),
        })
        .await?;
    fixture_sleep(&request.cancellation, Duration::from_millis(250)).await?;
    events
        .send(ModelEvent::ToolCallDelta {
            index: 0,
            id: None,
            name: None,
            arguments: r#"ker","prompt":"fixture stream"}"#.into(),
        })
        .await?;
    completed_tool_call(
        BACKGROUND_AGENT_CALL_ID,
        "agent",
        serde_json::json!({
            "agent_id": "worker",
            "prompt": "fixture stream",
        }),
    )
}

async fn child_questionnaire(
    prompt: &str,
    request: &ModelRequest<'_>,
) -> Result<ModelResponse, ProviderError> {
    if prompt == "fixture delayed child questionnaire" {
        fixture_sleep(&request.cancellation, Duration::from_secs(1)).await?;
    }
    if prompt == "fixture gated child questionnaire" {
        super::release::wait_for_release_or_cancel(
            ".rho-fixture-release-child-questionnaire",
            &request.cancellation,
        )
        .await?;
    }
    completed_tool_call(
        QUESTIONNAIRE_CALL_ID,
        "questionnaire",
        serde_json::json!({
            "title": "Background questionnaire",
            "reason": "Validate delegated host input routing.",
            "questions": [{
                "id": "color",
                "question": "Choose one color",
                "type": "choice",
                "choices": [
                    {
                        "label": "red",
                        "description": "A warm primary color"
                    },
                    {
                        "label": "blue",
                        "description": "A cool primary color"
                    }
                ],
                "default": "red",
                "required": true,
            }],
        }),
    )
}

async fn stream_steering(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    // Released by rho-tui-pty/src/scenarios/steering.rs once the steer shows
    // as pending, so the turn cannot end before the steer is queued.
    const RELEASE_MARKER: &str = ".rho-fixture-release-steering";
    super::release::consume_release(RELEASE_MARKER)?;
    events
        .send(ModelEvent::OutputDelta(
            "initial turn waiting for steering".into(),
        ))
        .await?;
    super::release::wait_for_release_or_cancel(RELEASE_MARKER, &request.cancellation).await?;
    completed("initial turn waiting for steering")
}

/// Streams more than the daemon keeps for a client that stopped reading: past
/// the 4,096 events it may fall behind and what its socket holds, then past
/// the 16 MiB replay buffer. Live reasoning is not saved, so the turn's saved
/// conversation stays small.
async fn stream_long_steering(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    // Released by rho-tui-pty/src/scenarios/steer_after_reset.rs once the
    // steer is accepted and the TUI is stopped.
    const RELEASE_MARKER: &str = ".rho-fixture-release-long-steering";
    super::release::consume_release(RELEASE_MARKER)?;
    let reply = "long turn waiting for steering";
    events.send(ModelEvent::OutputDelta(reply.into())).await?;
    super::release::wait_for_release_or_cancel(RELEASE_MARKER, &request.cancellation).await?;
    for _ in 0..20_000 {
        events.send(ModelEvent::ReasoningDelta("x".into())).await?;
    }
    for _ in 0..20 {
        let large = "x".repeat(1024 * 1024);
        events.send(ModelEvent::ReasoningDelta(large)).await?;
    }
    completed(reply)
}

async fn stream_gated_reply(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    // Released by rho-tui-pty/src/scenarios/side_chat.rs after hiding the aside.
    const RELEASE_MARKER: &str = ".rho-fixture-release-reply";
    super::release::consume_release(RELEASE_MARKER)?;
    events
        .send(ModelEvent::OutputDelta("reply waiting for release".into()))
        .await?;
    super::release::wait_for_release_or_cancel(RELEASE_MARKER, &request.cancellation).await?;
    let ending = "\nreply completed after release";
    events.send(ModelEvent::OutputDelta(ending.into())).await?;
    completed(format!("reply waiting for release{ending}"))
}

async fn stream_delay(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    events
        .send(ModelEvent::OutputDelta(
            "partial assistant before cancellation".into(),
        ))
        .await?;
    fixture_sleep(&request.cancellation, Duration::from_secs(30)).await?;
    completed("delay unexpectedly completed")
}

async fn stream_input_flood(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    let mut response = String::new();
    for index in 1..=400 {
        let chunk = format!("input flood event {index:03}\n");
        events.send(ModelEvent::OutputDelta(chunk.clone())).await?;
        response.push_str(&chunk);
        fixture_sleep(&request.cancellation, Duration::from_millis(5)).await?;
    }
    // Keep the turn live for scenarios using the ungated flood.
    fixture_sleep(&request.cancellation, Duration::from_secs(30)).await?;
    completed(response)
}

async fn stream_checkpointed_input_flood(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    // Released by rho-tui-pty/src/scenarios/{type_during_stream,side_chat}.rs.
    const RELEASE_MARKER: &str = ".rho-fixture-release-input-flood";
    // Clear a cancelled run's release before any output acknowledges readiness.
    // Never clear at a checkpoint: the harness may already have released it.
    super::release::consume_release(RELEASE_MARKER)?;
    // Preserve the original 400-delta workload. The startup and halfway gates
    // let each scenario choose when input and overlay work overlap the flood.
    for batch in [1..=10, 11..=200, 201..=400] {
        let last = *batch.end();
        for index in batch {
            events
                .send(ModelEvent::OutputDelta(format!(
                    "input flood event {index:03}\n"
                )))
                .await?;
            // Stream pacing only. Checkpoint receipts, not this delay, sync input.
            fixture_sleep(&request.cancellation, Duration::from_millis(5)).await?;
        }
        if last != 400 {
            super::release::wait_for_release_or_cancel(RELEASE_MARKER, &request.cancellation)
                .await?;
        }
    }
    // Only the scenario's empty-composer Esc can finish this turn.
    request.cancellation.cancelled().await;
    Err(ProviderError::interrupted("input flood stopped"))
}

async fn stream_scroll_checkpoint(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    let response = (1..=100)
        .map(|index| format!("scroll checkpoint event {index:03}\n"))
        .collect::<String>();
    events.send(ModelEvent::OutputDelta(response)).await?;
    fixture_sleep(&request.cancellation, Duration::from_secs(30)).await?;
    completed("scroll checkpoint unexpectedly completed")
}

async fn stream_failure(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    events
        .send(ModelEvent::OutputDelta(
            "partial assistant before forced stream termination".into(),
        ))
        .await?;
    fixture_sleep(&request.cancellation, Duration::from_millis(300)).await?;
    Err(ProviderError::new(
        ProviderErrorKind::Other,
        "deterministic forced stream termination",
        Retryability::Permanent,
    ))
}

/// Replies `reply`, which the provider ended early for `reason`.
async fn stopped_early(
    reply: &str,
    reason: ModelStopReason,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    events.send(ModelEvent::OutputDelta(reply.into())).await?;
    events.send(ModelEvent::Stopped(reason)).await?;
    completed(reply)
}

async fn stream_web_search(events: &ProviderEventSender) -> Result<ModelResponse, ProviderError> {
    events
        .send(ModelEvent::WebSearch("fixture search query".into()))
        .await?;
    let reply = "web search reply";
    events.send(ModelEvent::OutputDelta(reply.into())).await?;
    completed(reply)
}

/// Requests of `fixture provider retry`: each even one is a turn's first,
/// each odd one its retry. Per process, which in a daemon is the daemon's.
static PROVIDER_RETRY_REQUESTS: AtomicUsize = AtomicUsize::new(0);

/// Fails a turn's first request as rate limited, so the run retries it, and
/// holds the retry until the scenario releases it, so the retry's status
/// stays on screen until then.
async fn provider_retry(
    request: &ModelRequest<'_>,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    // Released by rho-tui-pty/src/scenarios/run_events.rs once the retry
    // shows.
    const RELEASE_MARKER: &str = ".rho-fixture-release-provider-retry";
    if PROVIDER_RETRY_REQUESTS
        .fetch_add(1, Ordering::SeqCst)
        .is_multiple_of(2)
    {
        super::release::consume_release(RELEASE_MARKER)?;
        // No retry-after, so the run waits its own first backoff.
        return Err(ProviderError::new(
            ProviderErrorKind::RateLimit,
            "deterministic rate limit",
            Retryability::Retryable,
        ));
    }
    super::release::wait_for_release_or_cancel(RELEASE_MARKER, &request.cancellation).await?;
    let reply = "reply after provider retry";
    events.send(ModelEvent::OutputDelta(reply.into())).await?;
    completed(reply)
}

/// Breaks off mid-reply and asks for the longest wait before a retry, which
/// the scenario cancels.
async fn provider_outage(events: &ProviderEventSender) -> Result<ModelResponse, ProviderError> {
    events
        .send(ModelEvent::OutputDelta("reply cut off".into()))
        .await?;
    Err(ProviderError::new(
        ProviderErrorKind::Unavailable,
        "deterministic outage",
        Retryability::Retryable,
    )
    .with_retry_after(std::time::Duration::from_secs(300)))
}

async fn stream_bulk(
    prompt: &str,
    events: &ProviderEventSender,
) -> Result<ModelResponse, ProviderError> {
    let response = bulk_response(prompt);
    events
        .send(ModelEvent::OutputDelta(response.clone()))
        .await?;
    completed(response)
}

fn bulk_response(prompt: &str) -> String {
    (1..=180)
        .map(|line| {
            format!(
                "{prompt} line {line:03}: deterministic transcript payload {}\n",
                "x".repeat(64)
            )
        })
        .collect()
}
