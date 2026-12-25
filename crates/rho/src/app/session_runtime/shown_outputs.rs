//! What a turn's finished calls showed that the model did not get, taken
//! from the run's events so a save keeps it with their results.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use rho_sdk::{model::Message, RunEvent, ToolCallId};
use serde_json::Value;

use crate::{
    session::tree::{finished_call, DisplayOutputs, ShownOutput, ShownSurface},
    tools::{
        code_mode::{script_calls, CODEMODE_TOOL_NAME},
        todo::changed_list,
        ui::ReportedSurface,
    },
};

/// A call that finished, and what it showed that the model did not get.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FinishedCall {
    call: String,
    diff: Option<String>,
    script_calls: Option<u64>,
    todo: Option<Value>,
    surfaces: Vec<Arc<ShownSurface>>,
}

/// Reads a turn's finished calls from its run's events.
#[derive(Default)]
pub(super) struct CallWatcher {
    /// `codemode` calls still running, with what their `ui` calls showed.
    scripts: BTreeMap<ToolCallId, Vec<Arc<ShownSurface>>>,
}

impl CallWatcher {
    /// The call `event` finishes, if it finishes one. Takes every event of
    /// the run, in order. Its text went through the session's secret filter
    /// before the event did; a surface is made of what the model wrote and
    /// of tool text filtered that way.
    pub(super) fn finished_by(&mut self, event: &RunEvent) -> Option<FinishedCall> {
        match event {
            RunEvent::ToolStarted { call_id, name, .. } if name == CODEMODE_TOOL_NAME => {
                self.scripts.insert(call_id.clone(), Vec::new());
                None
            }
            RunEvent::ToolUpdated { call_id, progress } => {
                let surfaces = self.scripts.get_mut(call_id)?;
                let ReportedSurface { shown, .. } = ReportedSurface::of(progress.metadata())?;
                // A call that waited reports its surface again as it returns.
                if surfaces.iter().all(|earlier| earlier.call != shown.call) {
                    surfaces.push(shown);
                }
                None
            }
            RunEvent::ToolFinished { call_id, result } => {
                let script = self.scripts.remove(call_id);
                let output = result.output();
                Some(FinishedCall {
                    call: call_id.to_string(),
                    diff: output
                        .and_then(|output| output.presentation().unified_diff())
                        .map(str::to_owned),
                    script_calls: output
                        .filter(|_| script.is_some())
                        .and_then(|output| script_calls(output.structured_content()?)),
                    todo: output.and_then(changed_list).cloned(),
                    surfaces: script.unwrap_or_default(),
                })
            }
            _ => None,
        }
    }

    /// The scripts still running as the run's events ended that showed a
    /// surface: a cancelled run does not report the calls it settles.
    pub(super) fn unfinished(&mut self) -> impl Iterator<Item = FinishedCall> {
        std::mem::take(&mut self.scripts)
            .into_iter()
            .filter(|(_, surfaces)| !surfaces.is_empty())
            .map(|(call, surfaces)| FinishedCall {
                call: call.to_string(),
                diff: None,
                script_calls: None,
                todo: None,
                surfaces,
            })
    }
}

/// What a turn's finished calls showed and its saves have yet to write. A
/// save writes a call's with its result, or after it: the run can save the
/// result before the pump has seen the call finish. Never before it, as when
/// a step holds the result back; and what no save wrote a result for is not
/// saved at all.
///
/// Some providers reuse a call id in every response, so a finish and a
/// result belong together by their place among those of their id.
#[derive(Debug, Default)]
pub(super) struct UnsavedOutputs {
    /// How many calls of each id finished.
    finished: HashMap<String, usize>,
    /// How many of their results the turn's saves wrote.
    written: HashMap<String, usize>,
    /// The finished calls that showed more than their result, each with its
    /// place among those of its id, from 1.
    unsaved: Vec<(usize, FinishedCall)>,
}

impl UnsavedOutputs {
    pub(super) fn record(&mut self, finished: FinishedCall) {
        let place = self.finished.entry(finished.call.clone()).or_default();
        *place += 1;
        if finished.diff.is_some()
            || finished.script_calls.is_some()
            || finished.todo.is_some()
            || !finished.surfaces.is_empty()
        {
            self.unsaved.push((*place, finished));
        }
    }

    /// The outputs a save that adds `rows` writes.
    pub(super) fn of(&self, rows: &[Message]) -> DisplayOutputs {
        self.unsaved
            .iter()
            .filter_map(|(place, finished)| {
                let added = rows
                    .iter()
                    .filter(|row| finished_call(row) == Some(&finished.call))
                    .count();
                let written = self.written.get(&finished.call).copied().unwrap_or(0) + added;
                Some(Arc::new(ShownOutput {
                    call: finished.call.clone(),
                    newer: written.checked_sub(*place)?,
                    diff: finished.diff.clone(),
                    script_calls: finished.script_calls,
                    todo: finished.todo.clone(),
                    surfaces: finished.surfaces.clone(),
                }))
            })
            .collect()
    }

    /// Whether every result written has what its call showed besides, which
    /// else a later save writes.
    pub(super) fn all_written(&self) -> bool {
        let seen = |(call, written): (&String, &usize)| {
            self.finished.get(call).is_some_and(|seen| seen >= written)
        };
        let owes = |(place, finished): &(usize, FinishedCall)| {
            self.written.get(&finished.call).is_some_and(|n| n >= place)
        };
        self.written.iter().all(seen) && !self.unsaved.iter().any(owes)
    }

    /// How many outputs wait for a save, for [`Self::mark_written`].
    pub(super) fn recorded(&self) -> usize {
        self.unsaved.len()
    }

    /// Records that a save wrote `rows`, with the outputs [`Self::of`] them,
    /// taken when `recorded` waited: calls that finished as the save wrote
    /// come after those, and wait for the next one.
    pub(super) fn mark_written(&mut self, rows: &[Message], recorded: usize) {
        for call in rows.iter().filter_map(finished_call) {
            *self.written.entry(call.to_owned()).or_default() += 1;
        }
        let written = &self.written;
        let mut index = 0..;
        self.unsaved.retain(|(place, finished)| {
            index.next() >= Some(recorded) || written.get(&finished.call).is_none_or(|n| n < place)
        });
    }
}

#[cfg(test)]
#[path = "shown_outputs_tests.rs"]
mod tests;
