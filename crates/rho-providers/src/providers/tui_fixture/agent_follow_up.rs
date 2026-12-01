//! A finished delegated run followed up through `agents message`, for the
//! PTY coverage of the follow-up's rail row.

use rho_sdk::{
    model::{Message, ModelRequest, ModelResponse},
    ProviderError,
};

use super::{completed, completed_tool_call, tool_result};

const PARENT: &str = "fixture agent follow-up";
const SPAWN: &str = "fixture-follow-up-agent";
const FOLLOW_UP: &str = "fixture-follow-up-message";
const FIRST_TASK: &str = "fixture follow-up first task";
const SECOND_TASK: &str = "fixture follow-up second task";
const FIRST_ANSWER: &str = "first follow-up child answer";
const SECOND_ANSWER: &str = "second follow-up child answer";
/// The follow-up's turn waits for it, so the PTY sees the run under way.
const RELEASE: &str = ".rho-fixture-release-follow-up";

pub(super) async fn intercept(
    prompt: &str,
    request: &ModelRequest<'_>,
) -> Option<Result<ModelResponse, ProviderError>> {
    match prompt {
        FIRST_TASK => return Some(completed(FIRST_ANSWER)),
        SECOND_TASK => {
            return Some(
                match super::release::wait_for_release_or_cancel(RELEASE, &request.cancellation)
                    .await
                {
                    Ok(()) => completed(SECOND_ANSWER),
                    Err(error) => Err(error),
                },
            )
        }
        PARENT if tool_result(request, SPAWN).is_none() => {
            return Some(completed_tool_call(
                SPAWN,
                "agent",
                serde_json::json!({"agent_id": "worker", "prompt": FIRST_TASK}),
            ))
        }
        PARENT => return Some(completed("follow-up agent dispatched")),
        _ => {}
    }
    // Each result reaches the parent in a turn its delivery wakes it for.
    if prompt.contains(SECOND_ANSWER) {
        return Some(completed("follow-up result received"));
    }
    if !prompt.contains(FIRST_ANSWER) {
        return None;
    }
    if tool_result(request, FOLLOW_UP).is_some() {
        return Some(completed("follow-up sent"));
    }
    // The start receipt, in the turn before: "agent <id> (worker) ...".
    let run = request.messages.iter().find_map(|message| match message {
        Message::ToolResult(result) if result.id == SPAWN => {
            result.content.split_whitespace().nth(1).map(str::to_owned)
        }
        _ => None,
    })?;
    Some(completed_tool_call(
        FOLLOW_UP,
        "agents",
        serde_json::json!({"action": "message", "id": run, "message": SECOND_TASK}),
    ))
}
