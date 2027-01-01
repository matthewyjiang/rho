//! How a turn ended, as its saves keep it for a replay to tell.

use rho_protocol::TurnError;
use serde::{Deserialize, Serialize};

use super::tree::{NodeId, ProjectedMessage, RestoredNode, SessionTree};

/// How a turn ended, recorded on the save that settled it
/// ([`TurnMark::turn_end`]): the saved, data-free form of the turn's
/// outcome, which says why the calls that save interrupted stopped. A new
/// end must stay a plain name, as `Unknown` reads only those, so rho 3.32
/// and before read those after `Failed` as `Unknown`; data an end needs goes
/// in a node field of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEnd {
    Completed,
    Cancelled,
    Failed,
    /// The model refused.
    Refused,
    /// The provider cut the answer off at its output token limit.
    TokenLimit,
    /// The turn used its model steps before it answered.
    StepLimit,
    /// Cancelled at the prompt's time limit.
    TimedOut,
    /// Cancelled at the deadline of its persistent reasoning, which clients
    /// hear as a failure.
    ReasoningDeadline,
    /// An end a later rho records, which reads as no end this one knows,
    /// so its node still loads. Never written.
    #[serde(other)]
    Unknown,
}

/// Where in its turn a save was made, recorded on its node
/// ([`TurnMark::turn_save`]). A turn whose saves no [`TurnEnd`] follows
/// was cut off: the daemon died in it, or its final save failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TurnSave {
    /// The turn's first save.
    Start,
    /// Any later one.
    Step,
}

/// How a turn ended, with what its replay tells of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettledTurn {
    pub end: TurnEnd,
    /// How many milliseconds the prompt had run by then; `None` for a turn
    /// saved before saves kept it.
    pub took_ms: Option<u64>,
    /// Whether the turn went on from the one before within one prompt, as
    /// an approved plan's implementation does, so that one's end is not the
    /// prompt's.
    pub continues: bool,
    /// Why it failed, as its clients were told live but for the session's
    /// secrets; `None` for a turn that did not fail, or that an older rho
    /// saved.
    pub failure: Option<TurnError>,
}

/// What a user row saved on its own is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UserRow {
    /// The prompt of a turn, which starts with it.
    Prompt,
    /// Context added between turns, as a shell command's output.
    Context,
}

/// What a save records of the turn it was made in, as fields of its node.
/// Rho before each field ignores it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct TurnMark {
    /// Where in its turn the save was made; `None` for one between turns,
    /// and in files written before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn_save: Option<TurnSave>,
    /// How the turn ended when this is its final save; `None` for every
    /// other save, and in files written before turn ends were recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) turn_end: Option<TurnEnd>,
    /// [`SettledTurn::took_ms`] of that end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn_ms: Option<u64>,
    /// [`SettledTurn::continues`] of that end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    turn_continues: bool,
    /// [`SettledTurn::failure`] of that end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn_error: Option<TurnError>,
    /// Only the processes this save tells the agent about, never a rolling
    /// copy of earlier saves. The result and its receipt share one append.
    #[cfg(unix)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) consumed_processes: Vec<String>,
}

impl TurnMark {
    /// The mark of the save that settles its turn.
    pub(crate) fn settling(save: TurnSave, settled: SettledTurn) -> Self {
        Self {
            turn_save: Some(save),
            turn_end: Some(settled.end),
            turn_ms: settled.took_ms,
            turn_continues: settled.continues,
            turn_error: settled.failure,
            #[cfg(unix)]
            consumed_processes: Vec::new(),
        }
    }

    /// The mark of a save outside Rho's own turns, by when the agent got the
    /// ends of `processes`.
    pub(crate) fn heard(#[cfg_attr(not(unix), allow(unused))] processes: Vec<String>) -> Self {
        Self {
            #[cfg(unix)]
            consumed_processes: processes,
            ..Self::default()
        }
    }

    /// A cut-off script can lose its calls' answers. Step checkpoints and
    /// normal turn completions include them.
    #[cfg(unix)]
    pub(crate) fn interrupted(&self) -> bool {
        match self.turn_end {
            None
            | Some(
                TurnEnd::Completed | TurnEnd::Refused | TurnEnd::TokenLimit | TurnEnd::StepLimit,
            ) => false,
            Some(
                TurnEnd::Cancelled
                | TurnEnd::Failed
                | TurnEnd::TimedOut
                | TurnEnd::ReasoningDeadline
                | TurnEnd::Unknown,
            ) => true,
        }
    }

    /// Whether a turn made the save, as far as its file says.
    pub(super) fn in_turn(&self) -> bool {
        self.turn_save.is_some()
    }

    /// How the turn ended, when this is its final save.
    fn settled(&self) -> Option<SettledTurn> {
        Some(SettledTurn {
            end: self.turn_end?,
            took_ms: self.turn_ms,
            continues: self.turn_continues,
            failure: self.turn_error.clone(),
        })
    }
}

/// The mark of a save its turn goes on after.
impl From<TurnSave> for TurnMark {
    fn from(save: TurnSave) -> Self {
        Self {
            turn_save: Some(save),
            ..Self::default()
        }
    }
}

/// A turn that ended as `end`, when nothing more is known of it.
impl From<TurnEnd> for SettledTurn {
    fn from(end: TurnEnd) -> Self {
        Self {
            end,
            took_ms: None,
            continues: false,
            failure: None,
        }
    }
}

/// Notes on `rows`, which `tree` shows along the branch through node `last`,
/// how each turn ended, on the turn's last row.
pub(super) fn close_turns(
    rows: &mut [ProjectedMessage],
    tree: &SessionTree,
    last: &NodeId,
) -> anyhow::Result<()> {
    let mut end = 0;
    // Where the rows of a turn that saved no end yet stop.
    let mut open = None;
    for node in tree.path_to(last)? {
        // A node's rows are next to each other. One without an origin is a
        // result the load added for a call of the node before it.
        end += rows[end..]
            .iter()
            .take_while(|row| row.origin.as_ref().is_none_or(|at| at.node == *node.id()))
            .count();
        let settled = node.turn().settled();
        match (node.turn().turn_save, &settled) {
            (Some(TurnSave::Step), _) => {}
            // An end without the mark is a whole turn's an older rho ran.
            (Some(TurnSave::Start), _) | (None, Some(_)) => cut_off(rows, open.take()),
            (None, None) => continue,
        }
        if let Some(settled) = settled {
            open = None;
            close(&mut rows[..end], settled);
        } else {
            // One that goes on in another branch was not cut off here: the
            // conversation moved back into it.
            open = (!goes_on(tree, node)).then_some(end);
        }
    }
    cut_off(rows, open);
    Ok(())
}

/// Whether a save after `node`, on any branch of `tree`, is of the turn
/// `node` was saved in.
fn goes_on(tree: &SessionTree, node: &RestoredNode) -> bool {
    tree.children(node.id())
        .iter()
        .filter_map(|child| tree.node(child))
        .any(|child| child.turn().turn_save == Some(TurnSave::Step))
}

/// Closes the turn whose rows stop at `open`, if any, as one cut off.
fn cut_off(rows: &mut [ProjectedMessage], open: Option<usize>) {
    if let Some(end) = open {
        close(&mut rows[..end], TurnEnd::Cancelled.into());
    }
}

/// Notes `settled` on the last of `rows`. A last row that has an end already
/// is an earlier turn's: `settled` is of one that saved no row, and shows
/// nowhere.
fn close(rows: &mut [ProjectedMessage], settled: SettledTurn) {
    if settled.continues {
        if let Some(earlier) = rows.iter_mut().rev().find(|row| row.settled.is_some()) {
            earlier.settled = None;
        }
    }
    if let Some(last) = rows.last_mut() {
        last.settled.get_or_insert(settled);
    }
}

#[cfg(test)]
#[path = "settled_turn_tests.rs"]
mod tests;
