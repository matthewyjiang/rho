//! What a turn's finished calls showed that the model did not get, taken
//! from the run's events so a save keeps it with their results.

use std::{
    collections::{BTreeSet, HashSet},
    sync::Arc,
};

use rho_sdk::{model::Message, RunEvent, ToolCallId};

use crate::{
    session::tree::{DisplayOutputs, ShownOutput},
    tools::code_mode::CODEMODE_TOOL_NAME,
};

/// The calls of one turn whose output needs more than their finish says.
#[derive(Default)]
pub(super) struct ShownOutputs {
    /// `codemode` calls still running.
    scripts: BTreeSet<ToolCallId>,
}

impl ShownOutputs {
    /// What the call `event` finishes showed besides its result, if it
    /// showed more. Takes every event of the run, in order. Its text went
    /// through the session's secret filter before the event did.
    pub(super) fn finished_by(&mut self, event: &RunEvent) -> Option<ShownOutput> {
        match event {
            RunEvent::ToolStarted { call_id, name, .. } if name == CODEMODE_TOOL_NAME => {
                self.scripts.insert(call_id.clone());
                None
            }
            RunEvent::ToolFinished { call_id, result } => {
                let is_script = self.scripts.remove(call_id);
                let output = result.output()?;
                let diff = output.presentation().unified_diff().map(str::to_owned);
                let script_calls = output
                    .structured_content()
                    .filter(|_| is_script)
                    .and_then(|data| data.get("calls")?.as_u64());
                (diff.is_some() || script_calls.is_some()).then(|| ShownOutput {
                    call: call_id.to_string(),
                    diff,
                    script_calls,
                })
            }
            _ => None,
        }
    }
}

/// The outputs a turn's saves have yet to write. A save writes one with its
/// call's result, or after it: the run can save the result before the pump
/// has seen the call finish. Never before it, as when a step holds the
/// result back; and one whose result no save wrote is not saved at all.
#[derive(Debug, Default)]
pub(super) struct UnsavedOutputs {
    outputs: DisplayOutputs,
    /// The calls whose results the turn's saves wrote.
    results: HashSet<String>,
}

impl UnsavedOutputs {
    pub(super) fn record(&mut self, output: ShownOutput) {
        self.outputs.push(Arc::new(output));
    }

    /// The outputs a save that adds `rows` writes.
    pub(super) fn of(&self, rows: &[Message]) -> DisplayOutputs {
        let added: HashSet<_> = result_calls(rows).collect();
        self.outputs
            .iter()
            .filter(|output| {
                added.contains(output.call.as_str()) || self.results.contains(&output.call)
            })
            .cloned()
            .collect()
    }

    /// Records that a save wrote `rows`, with the outputs [`Self::of`] them.
    pub(super) fn mark_written(&mut self, rows: &[Message]) {
        self.results.extend(result_calls(rows).map(str::to_owned));
        self.outputs
            .retain(|output| !self.results.contains(&output.call));
    }
}

/// The calls whose results are among `rows`.
fn result_calls(rows: &[Message]) -> impl Iterator<Item = &str> {
    rows.iter().filter_map(|row| match row {
        Message::ToolResult(result) => Some(result.id.as_str()),
        _ => None,
    })
}

#[cfg(test)]
#[path = "shown_outputs_tests.rs"]
mod tests;
