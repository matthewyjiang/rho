//! Compact model-facing text for the process tool.

use super::{
    stop::{StopEnd, Stopped},
    types::{Snapshot, State, Stream},
};

pub(super) fn format_snapshot(snapshot: &Snapshot) -> String {
    format_with_facts(snapshot, Vec::new())
}

/// [`format_snapshot`] with `facts` as further header lines.
fn format_with_facts(snapshot: &Snapshot, facts: Vec<String>) -> String {
    let mut lines = vec![
        format!("process_id: {}", snapshot.process_id),
        format!("command: {}", encode_header_value(&snapshot.command)),
        format!("state: {}", snapshot.state.as_wire_str()),
        format!("next: {}", snapshot.next_cursor),
    ];
    if snapshot.truncated {
        lines.push(format!("truncated: first={}", snapshot.first_cursor));
    }
    if snapshot.output_pending {
        lines.push("pending".into());
    }
    if let Some(code) = failure_exit_code(snapshot) {
        lines.push(format!("exit: {code}"));
    }
    if let Some(detail) = &snapshot.terminal_detail {
        lines.push(format!("detail: {detail}"));
    }
    lines.extend(facts);
    lines.extend(snapshot.note.clone());
    let header_len = lines.len();
    push_stream(&mut lines, "stdout", snapshot, Stream::Stdout);
    push_stream(&mut lines, "stderr", snapshot, Stream::Stderr);
    if lines.len() > header_len {
        lines.insert(header_len, String::new());
    }
    lines.join("\n")
}

#[derive(Clone, serde::Serialize, schemars::JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(super) enum ProcessOutput {
    Snapshot {
        #[serde(flatten)]
        snapshot: Snapshot,
        #[serde(skip_serializing_if = "Option::is_none")]
        output_budget: Option<OutputBudget>,
    },
    /// An agent's stop, answered with the process's end.
    Stopped(StopEnd),
    /// Stop is an accepted request here, not a fabricated process state.
    StopRequested {
        process_id: String,
        /// Set when the process outlived the stop's wait, this long.
        #[serde(skip_serializing_if = "Option::is_none")]
        still_running_after_seconds: Option<u64>,
    },
}

/// Script-visible accounting when JSON overhead requires a smaller output page.
#[derive(Clone, serde::Serialize, schemars::JsonSchema)]
pub(super) struct OutputBudget {
    max_output_bytes: usize,
    received_bytes: usize,
    deferred_chunks: usize,
    omitted_chunks: usize,
}

/// Whether the process failed, other than by being stopped.
fn failed_by_itself(snapshot: &Snapshot) -> bool {
    match snapshot.state {
        State::Starting | State::Running | State::Terminated => false,
        State::Exited => snapshot.exit_code != Some(0),
        State::TimedOut | State::FailedToStart => true,
    }
}

pub(super) fn render_snapshot(snapshot: Snapshot) -> rho_tools::Rendered<ProcessOutput> {
    let failed = snapshot.state == State::Terminated || failed_by_itself(&snapshot);
    rho_tools::Rendered::new(
        format_snapshot(&snapshot),
        ProcessOutput::Snapshot {
            snapshot,
            output_budget: None,
        },
    )
    .failed_if(failed)
}

/// Start result; marks a service, and says whether a task's hold warms,
/// given the route at start time.
pub(super) fn render_start(
    snapshot: Snapshot,
    role: super::ProcessRole,
) -> rho_tools::Rendered<ProcessOutput> {
    use super::{types::KeepWarm, ProcessRole};
    let line = match role {
        ProcessRole::Service => {
            Some("kind: service (does not hold the turn or wake the session when it exits)")
        }
        // A task that exited or failed before the result was built holds nothing.
        ProcessRole::Task { .. } if !snapshot.state.is_live() => None,
        ProcessRole::Task { keep_warm } => match keep_warm {
            KeepWarm::Off => None,
            KeepWarm::On => Some(
                "keep_warm: on (Rho warms the prompt cache while this runs and you are idle; stops at exit, stop, the warm-up budget, or a model switch to a route that cannot warm)",
            ),
            KeepWarm::Unavailable => Some(
                "keep_warm: unavailable (this model route cannot send capped requests, so the prompt cache will expire while you idle)",
            ),
        },
    };
    let rendered = render_snapshot(snapshot);
    match line {
        Some(line) => rendered.map_text(|text| format!("{text}\n{line}")),
        None => rendered,
    }
}

/// Page script data without changing model text. Poll cursors are stateless, so
/// a later poll can retrieve deferred chunks while they remain retained.
pub(super) fn limit_process_data(
    rendered: rho_tools::Rendered<ProcessOutput>,
    max_output_bytes: usize,
) -> Result<rho_tools::Rendered<ProcessOutput>, rho_sdk::tool::ToolError> {
    let Some(mut data) = rendered.data().cloned() else {
        return Ok(rendered);
    };
    let received_bytes = serialized_bytes(&data)?;
    if received_bytes <= max_output_bytes {
        return Ok(rendered);
    }
    match &mut data {
        ProcessOutput::Snapshot { output_budget, .. } => {
            *output_budget = Some(OutputBudget {
                max_output_bytes,
                received_bytes,
                deferred_chunks: 0,
                omitted_chunks: 0,
            });
        }
        // Its text is already within the limit and has the output.
        ProcessOutput::Stopped(end) => {
            end.leave_out_output();
            let text = rendered.text().to_owned();
            return Ok(rho_tools::Rendered::new(text, data).failed_if(rendered.is_failure()));
        }
        ProcessOutput::StopRequested { .. } => return Ok(rendered),
    }
    let mut bytes = serialized_bytes(&data)?;
    while bytes > max_output_bytes {
        match &mut data {
            ProcessOutput::Snapshot {
                snapshot,
                output_budget,
            } => {
                let Some(chunk) = snapshot.chunks.pop() else {
                    // Pathological control-only metadata (such as a huge command)
                    // still falls through to the existing limit_data safety net.
                    break;
                };
                let budget = output_budget.as_mut().expect("snapshot budget initialized");
                // Each removed chunk is serialized only once. A nonempty array
                // also loses the comma before its former final element.
                bytes -= serialized_bytes(&chunk)? + usize::from(!snapshot.chunks.is_empty());
                let mutable_bytes = |snapshot: &Snapshot, budget: &OutputBudget| {
                    serialized_bytes(&(
                        snapshot.next_cursor,
                        snapshot.output_pending,
                        budget.deferred_chunks,
                        budget.omitted_chunks,
                    ))
                };
                let previous = mutable_bytes(snapshot, budget)?;
                if snapshot.chunks.is_empty() {
                    // Match poll_bounded: consume an indivisible oversized chunk
                    // rather than leave every subsequent poll stuck on it.
                    snapshot.next_cursor = chunk.cursor + 1;
                    snapshot.output_pending = snapshot.next_cursor < snapshot.available_cursor;
                    budget.omitted_chunks += 1;
                } else {
                    snapshot.next_cursor = chunk.cursor;
                    snapshot.output_pending = true;
                    budget.deferred_chunks += 1;
                }
                // Account for decimal-width and true/false changes without
                // serializing the unchanged command, detail, or retained chunks.
                bytes = bytes - previous + mutable_bytes(snapshot, budget)?;
            }
            ProcessOutput::Stopped(_) | ProcessOutput::StopRequested { .. } => {
                unreachable!("snapshot budget initialized")
            }
        }
    }
    Ok(rho_tools::Rendered::new(rendered.text().to_owned(), data).failed_if(rendered.is_failure()))
}

fn serialized_bytes(value: &impl serde::Serialize) -> Result<usize, rho_sdk::tool::ToolError> {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .map_err(|error| {
            rho_sdk::tool::ToolError::new(
                rho_sdk::tool::ToolErrorKind::Execution,
                error.to_string(),
            )
        })
}

/// The answer to an agent's stop. The end it asked for is no failure, whatever
/// the exit code.
pub(super) fn render_stop(
    process_id: String,
    stopped: Stopped,
) -> rho_tools::Rendered<ProcessOutput> {
    let requested = format!("process_id: {process_id}\nstop requested");
    match stopped {
        Stopped::Ended(end) => {
            let failed = failed_by_itself(&end.snapshot);
            rho_tools::Rendered::new(format_stop_end(&end), ProcessOutput::Stopped(end))
                .failed_if(failed)
        }
        Stopped::Requested => {
            let still_running_after_seconds = None;
            rho_tools::Rendered::new(
                requested,
                ProcessOutput::StopRequested {
                    process_id,
                    still_running_after_seconds,
                },
            )
        }
        Stopped::StillRunning(waited) => {
            let waited = waited.as_secs();
            rho_tools::Rendered::new(
                format!(
                    "{requested}\nstill running: after {waited}s; its result is delivered when it exits"
                ),
                ProcessOutput::StopRequested {
                    process_id,
                    still_running_after_seconds: Some(waited),
                },
            )
        }
    }
}

fn format_stop_end(end: &StopEnd) -> String {
    let mut facts = vec![format!(
        "ran: {}",
        rho_other_agents::subagent::format_elapsed_secs(end.snapshot.runtime_seconds as u64)
    )];
    if let Some(signal) = end.signal {
        facts.push(format!("signal: {signal}"));
    }
    match end.left_out_from {
        Some(cursor) => facts.push(format!(
            "start left out: poll from cursor {cursor}, then each `next`, reads all output"
        )),
        None if end.unread_from > 0 => facts.push(format!(
            "output: from cursor {}, after your last poll",
            end.unread_from
        )),
        None => {}
    }
    format_with_facts(&end.snapshot, facts)
}

/// The most bytes [`format_stop_end`] adds to the output of `end`, which has
/// none yet.
pub(super) fn stop_header_len(end: &StopEnd) -> usize {
    let mut widest = end.clone();
    widest.left_out_from = Some(end.snapshot.next_cursor);
    format_stop_end(&widest).len() + "\n\nstdout:\n\nstderr:\n".len()
}

/// Encode a snapshot header value so it cannot inject extra header lines.
pub(crate) fn encode_header_value(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => encoded.push_str("\\\\"),
            '\n' => encoded.push_str("\\n"),
            '\r' => encoded.push_str("\\r"),
            other => encoded.push(other),
        }
    }
    encoded
}

/// Inverse of [`encode_header_value`] for compact snapshot cards.
pub(crate) fn decode_header_value(value: &str) -> String {
    let mut decoded = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            decoded.push(character);
            continue;
        }
        match chars.next() {
            Some('\\') => decoded.push('\\'),
            Some('n') => decoded.push('\n'),
            Some('r') => decoded.push('\r'),
            Some(other) => {
                decoded.push('\\');
                decoded.push(other);
            }
            None => decoded.push('\\'),
        }
    }
    decoded
}

fn failure_exit_code(snapshot: &Snapshot) -> Option<i32> {
    let code = snapshot.exit_code?;
    match snapshot.state {
        State::Starting | State::Running => None,
        State::Exited if code == 0 => None,
        State::Exited | State::Terminated | State::TimedOut | State::FailedToStart => Some(code),
    }
}

fn push_stream(lines: &mut Vec<String>, label: &str, snapshot: &Snapshot, stream: Stream) {
    let mut body = String::new();
    for chunk in &snapshot.chunks {
        if chunk.stream == stream {
            body.push_str(&chunk.text);
        }
    }
    if body.is_empty() {
        return;
    }
    lines.push(format!("{label}:"));
    lines.push(body);
}

#[cfg(test)]
#[path = "output_tests.rs"]
mod tests;
