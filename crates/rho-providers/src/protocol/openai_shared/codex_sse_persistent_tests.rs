use pretty_assertions::assert_eq;
use serde_json::{json, Value};

use super::*;
use crate::model::ModelEvent;

/// What a host keeps from a persistent turn's stream: replayable output items
/// with their positions, and hosted activity.
#[derive(Debug, PartialEq)]
enum Kept {
    Replay(Option<usize>, Value),
    Activity(String, String),
}

// Covers: a persistent turn's timing items are kept for replay with their
// output positions, including a completed-only item at its index in the
// completed output, and each hosted clock check shows once even when
// response.completed restates it
// Owner: openai Responses SSE parse
#[test]
fn persistent_timing_items_are_kept_for_replay_and_clock_checks_show_once() {
    let deadline = json!({"type": "reasoning_deadline", "id": "rd_1", "deadline": "2026-12-09T14:00:00Z", "reason": "activated"});
    let clock_call = json!({"type": "clock_call", "id": "cc_1", "call_id": "call_c"});
    let clock_output = json!({"type": "clock_call_output", "id": "cco_1", "call_id": "call_c", "output": "2026-12-08T14:20:00Z"});
    let reminder = json!({"type": "current_time_reminder", "id": "ctr_1", "current_time": "2026-12-08T14:00:00Z"});
    let done = |index: usize, item: &Value| json!({"type": "response.output_item.done", "output_index": index, "item": item});
    let events = [
        done(0, &deadline),
        done(1, &clock_call),
        done(2, &clock_output),
        json!({"type": "response.output_text.delta", "delta": "done"}),
        json!({"type": "response.completed", "response": {"id": "resp_1", "output": [
            deadline.clone(), clock_call.clone(), clock_output.clone(), reminder.clone(),
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "done"}]},
        ]}}),
    ];

    let mut state = CodexSseState::default();
    let mut kept = Vec::new();
    let mut on_event: Option<&mut (dyn FnMut(ModelEvent) -> Result<(), ModelError> + Send)> =
        Some(&mut |event| {
            match event {
                ModelEvent::ProviderContext { position, data, .. } => {
                    kept.push(Kept::Replay(position, data));
                }
                ModelEvent::HostedToolActivity { name, detail } => {
                    kept.push(Kept::Activity(name, detail));
                }
                _ => {}
            }
            Ok(())
        });
    for event in &events {
        handle_codex_sse_value(event, &mut state, &mut on_event, CodexTransport::HttpSse).unwrap();
    }

    assert_eq!(
        kept,
        [
            Kept::Replay(Some(0), deadline),
            Kept::Replay(Some(1), clock_call),
            Kept::Replay(Some(2), clock_output),
            Kept::Activity("clock".into(), "2026-12-08T14:20:00Z".into()),
            Kept::Replay(Some(3), reminder),
        ]
    );
}
