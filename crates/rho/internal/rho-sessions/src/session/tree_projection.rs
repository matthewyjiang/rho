//! A branch's display rows, including the rows a compaction adds.
use super::{
    display::{DisplayRecord, RowSource, SavedRow},
    records::RecordReader,
    DisplayRowOrigin, NodeId, ProjectedMessage, RestoredNode, SessionNodeKind, SessionTree,
    StoredDisplayMessage,
};
use crate::display_transcript::{DisplayRow, DisplayTranscript, COMPACTION_TITLE};
use crate::session::{
    display_marks::{attach_outputs, DisplayOutputs},
    loaded_history::{normalize_display, projected_row},
    settled_turn::{close_turns, goes_on, TurnMark},
};
use std::{collections::HashMap, sync::Arc};

#[path = "tree_groups.rs"]
pub(super) mod groups;

/// A projection and the places that can supply its original rows again.
#[derive(Default)]
pub struct DisplayRows {
    pub rows: Vec<ProjectedMessage>,
    pub(crate) final_group: bool,
    /// Last physical row consumed, even when a legacy image was folded into a result.
    pub(crate) through: Option<DisplayRowOrigin>,
    sources: HashMap<DisplayRowOrigin, RowSource>,
}

impl DisplayRows {
    pub(crate) fn saved(&self, row: &ProjectedMessage) -> SavedRow {
        match row.origin.as_ref().and_then(|at| self.sources.get(at)) {
            Some(source) => source.save(row),
            None => SavedRow::Inline(Box::new(row.clone())),
        }
    }
}

type Located = (DisplayRowOrigin, StoredDisplayMessage);

struct DisplayNode {
    id: NodeId,
    source: Option<Arc<DisplayRecord>>,
    resident: Option<(Vec<Located>, DisplayOutputs)>,
    extra: Vec<Located>,
    turn: TurnMark,
    goes_on: bool,
    visible: bool,
    links: Arc<[groups::Link]>,
}

/// Only the requested branch suffix. No session lock is needed to read it.
#[derive(Default)]
pub(crate) struct DisplayPlan {
    nodes: Vec<DisplayNode>,
    suffix: bool,
    after: Option<DisplayRowOrigin>,
}

impl SessionTree {
    pub(crate) fn projected_display(
        &self,
        target_id: &NodeId,
    ) -> anyhow::Result<Vec<StoredDisplayMessage>> {
        let plan = self.display_plan(target_id, /*after*/ None)?;
        Ok(plan
            .read_rows(/*sources*/ None, &mut RecordReader::default())?
            .into_iter()
            .map(|(_, row)| row)
            .collect())
    }

    pub(in crate::session) fn active_display_plan(&self) -> anyhow::Result<DisplayPlan> {
        self.active_leaf_id().map_or_else(
            || Ok(DisplayPlan::default()),
            |id| self.display_plan(id, /*after*/ None),
        )
    }

    pub(in crate::session) fn display_plan(
        &self,
        target: &NodeId,
        after: Option<&DisplayRowOrigin>,
    ) -> anyhow::Result<DisplayPlan> {
        let mut nodes = Vec::new();
        let path = self.path_back_to(target, after.map(|row| &row.node))?;
        let suffix = after.is_some();
        let mut after = after;
        for node in path {
            let extra = Self::extra_rows(node);
            if after.is_some_and(|origin| {
                origin.node == *node.id()
                    && Some(origin.row)
                        == extra
                            .last()
                            .map(|(at, _)| at.row)
                            .or_else(|| node.indexed.as_ref()?.last)
            }) {
                after = None;
                continue;
            }
            let (resident, visible) = match &node.indexed {
                // A metadata-only save can end a turn, but has nothing to read.
                Some(index) if index.last.is_none() && index.links.is_empty() => {
                    (Some((Vec::new(), Vec::new())), false)
                }
                Some(index) => (None, index.last.is_some()),
                None => {
                    let rows = located(node.id(), &node.record.display_messages);
                    let visible = !rows.is_empty();
                    (Some((rows, node.record.display_outputs.clone())), visible)
                }
            };
            let links = node.indexed.as_ref().map_or_else(
                || {
                    groups::links(&node.record.display_messages, &node.record.display_outputs)
                        .into()
                },
                |index| index.links.clone(),
            );
            nodes.push(DisplayNode {
                id: node.id().clone(),
                source: self.display_record(node, &links),
                resident,
                visible: visible || !extra.is_empty(),
                extra,
                turn: node.turn().clone(),
                goes_on: goes_on(self, node),
                links,
            });
        }
        Ok(DisplayPlan {
            nodes,
            suffix,
            after: after.cloned(),
        })
    }

    fn extra_rows(node: &RestoredNode) -> Vec<Located> {
        let mut display = Vec::new();
        if node.kind() == SessionNodeKind::Compaction {
            let row = match node.compaction_facts() {
                Some(facts) => match &facts.handoff {
                    Some(handoff) => DisplayRow::Handoff {
                        counts: facts.counts(),
                        handoff: handoff.clone(),
                    },
                    None => DisplayRow::Compaction(facts.counts()),
                },
                // A node saved before compactions kept their facts has
                // too few counts for a compaction row: a notice says
                // what it knows.
                None => DisplayRow::Notice(
                    match (
                        node.facts().compaction.last_previous_tokens(),
                        node.facts().compaction.last_current_tokens(),
                    ) {
                        (Some(previous), Some(current)) => {
                            format!("{COMPACTION_TITLE}\n{previous} → {current} estimated tokens")
                        }
                        _ => COMPACTION_TITLE.to_owned(),
                    },
                ),
            };
            let updated = node
                .compaction_facts()
                .and_then(|facts| facts.instructions.as_ref())
                .map(|_| DisplayRow::InstructionsUpdated);
            let first = node
                .indexed
                .as_ref()
                .map_or(node.record.display_messages.len(), |index| index.len);
            display.extend(
                [row]
                    .into_iter()
                    .chain(updated)
                    .enumerate()
                    .map(|(index, row)| {
                        (
                            DisplayRowOrigin {
                                node: node.id().clone(),
                                row: first + index,
                            },
                            StoredDisplayMessage::new(
                                node.record.timestamp.clone(),
                                DisplayTranscript(vec![row]).display_message(),
                            ),
                        )
                    }),
            );
        }
        display
    }
}

fn located(id: &NodeId, rows: &[StoredDisplayMessage]) -> Vec<Located> {
    crate::session::display_rows::shown_rows(rows)
        .map(|(row, message)| {
            (
                DisplayRowOrigin {
                    node: id.clone(),
                    row,
                },
                message.clone(),
            )
        })
        .collect()
}

impl DisplayPlan {
    fn read_rows(
        &self,
        mut sources: Option<&mut HashMap<DisplayRowOrigin, RowSource>>,
        reader: &mut RecordReader,
    ) -> anyhow::Result<Vec<Located>> {
        let mut display = Vec::new();

        for node in &self.nodes {
            let read;
            let (rows, outputs) = match &node.resident {
                Some(resident) => resident,
                None => {
                    let record = node.source.as_ref().expect("indexed record").read(reader)?;
                    read = (
                        located(&record.id, &record.display_messages),
                        record.display_outputs,
                    );
                    &read
                }
            };
            if let (Some(sources), Some(source)) = (sources.as_deref_mut(), &node.source) {
                for (origin, row) in rows {
                    sources.insert(
                        origin.clone(),
                        RowSource::new(source.clone(), origin.row, &row.message),
                    );
                }
            }
            display.extend(rows.iter().cloned());
            attach_outputs(&mut display, outputs, |origin, output| {
                if let Some(row) = sources.as_deref_mut().and_then(|map| map.get_mut(origin)) {
                    row.output = node.source.clone().map(|source| (source, output));
                }
            });
            display.extend(node.extra.iter().cloned());
        }
        if let Some(after) = &self.after {
            let at = display
                .iter()
                .position(|(origin, _)| origin == after)
                .ok_or_else(|| anyhow::anyhow!("the saved branch moved during the turn"))?;
            display.drain(..=at);
        }
        Ok(display)
    }

    pub(in crate::session) fn read(&self) -> anyhow::Result<DisplayRows> {
        self.read_with(&mut RecordReader::default())
    }

    fn read_with(&self, reader: &mut RecordReader) -> anyhow::Result<DisplayRows> {
        let mut sources = HashMap::new();
        let rows = self.read_rows(Some(&mut sources), reader)?;
        let through = rows.last().map(|(origin, _)| origin.clone());
        let mut nodes = self.nodes.iter().peekable();
        let rows = rows
            .into_iter()
            .map(|(origin, row)| {
                while nodes.peek().is_some_and(|node| node.id != origin.node) {
                    nodes.next();
                }
                let node = nodes.peek().expect("rows follow path order");
                ProjectedMessage {
                    turn_end: node.turn.turn_end,
                    in_turn: node.turn.in_turn(),
                    ..projected_row(origin, row)
                }
            })
            .collect();
        Ok(DisplayRows {
            final_group: true,
            rows,
            sources,
            through,
        })
    }

    pub(in crate::session) fn settled(self) -> anyhow::Result<DisplayRows> {
        self.settled_with(&mut RecordReader::default())
    }

    fn settled_with(self, reader: &mut RecordReader) -> anyhow::Result<DisplayRows> {
        let mut display = self.read_with(reader)?;
        normalize_display(&mut display.rows);
        close_turns(
            &mut display.rows,
            self.nodes
                .iter()
                .map(|node| (&node.id, &node.turn, node.goes_on)),
        );
        Ok(display)
    }
}
