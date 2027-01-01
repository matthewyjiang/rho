//! A branch's display rows, including the rows a compaction adds.
use super::{DisplayRowOrigin, NodeId, SessionNodeKind, SessionTree, StoredDisplayMessage};
use crate::{
    display_transcript::{DisplayRow, DisplayTranscript, COMPACTION_TITLE},
    session::display_marks::attach_outputs,
};

impl SessionTree {
    pub(crate) fn projected_display(
        &self,
        target_id: &NodeId,
    ) -> anyhow::Result<Vec<StoredDisplayMessage>> {
        Ok(self
            .projected_display_rows(target_id)?
            .into_iter()
            .map(|(_, row)| row)
            .collect())
    }

    /// [`Self::projected_display`] with the place each row was saved.
    pub(crate) fn projected_display_rows(
        &self,
        target_id: &NodeId,
    ) -> anyhow::Result<Vec<(DisplayRowOrigin, StoredDisplayMessage)>> {
        self.project_since(target_id, /*after*/ None)
    }

    pub(in crate::session) fn project_since(
        &self,
        target_id: &NodeId,
        after: Option<&DisplayRowOrigin>,
    ) -> anyhow::Result<Vec<(DisplayRowOrigin, StoredDisplayMessage)>> {
        let mut display = Vec::new();
        for node in self.path_back_to(target_id, after.map(|row| &row.node))? {
            let origin = |row| DisplayRowOrigin {
                node: node.id().clone(),
                row,
            };
            display.extend(
                node.shown_rows()
                    .map(|(row, message)| (origin(row), message.clone())),
            );
            attach_outputs(&mut display, &node.record.display_outputs);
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
                            (Some(previous), Some(current)) => format!(
                                "{COMPACTION_TITLE}\n{previous} → {current} estimated tokens"
                            ),
                            _ => COMPACTION_TITLE.to_owned(),
                        },
                    ),
                };
                let updated = node
                    .compaction_facts()
                    .and_then(|facts| facts.instructions.as_ref())
                    .map(|_| DisplayRow::InstructionsUpdated);
                let first = node.record.display_messages.len();
                display.extend(
                    [row]
                        .into_iter()
                        .chain(updated)
                        .enumerate()
                        .map(|(index, row)| {
                            (
                                origin(first + index),
                                StoredDisplayMessage::new(
                                    node.record.timestamp.clone(),
                                    DisplayTranscript(vec![row]).display_message(),
                                ),
                            )
                        }),
                );
            }
        }
        if let Some(after) = after {
            let at = display
                .iter()
                .position(|(origin, _)| origin == after)
                .ok_or_else(|| anyhow::anyhow!("the saved branch moved during the turn"))?;
            display.drain(..=at);
        }
        Ok(display)
    }
}
