//! Read a settled turn at a time, keeping together the records a later
//! result, display output or continued turn still needs.
use super::{
    DisplayNode, DisplayOutputs, DisplayPlan, DisplayRows, RecordReader, StoredDisplayMessage,
};
use rho_sdk::model::{ContentBlock, Message};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::session::tree) enum Link {
    Open {
        row: usize,
        id: String,
    },
    Result {
        row: usize,
        id: String,
        finished: bool,
    },
    Output {
        id: String,
        newer: usize,
    },
    Image {
        id: String,
    },
}

pub(in crate::session::tree) fn links(
    rows: &[StoredDisplayMessage],
    outputs: &DisplayOutputs,
) -> Vec<Link> {
    let mut links = Vec::new();
    for (index, row) in crate::session::display_rows::shown_rows(rows) {
        if let Message::ToolResult(result) = &row.message {
            links.push(Link::Result {
                row: index,
                id: result.id.clone(),
                finished: !result.is_interrupted(),
            });
            continue;
        }
        let blocks = match &row.message {
            Message::AbortedAssistant(assistant) => &assistant.content[..],
            Message::User(_) => {
                if let Some(id) = rho_sdk::model::legacy_tool_image_call_id(&row.message) {
                    links.push(Link::Image { id });
                }
                continue;
            }
            message => message.completed_assistant_content().unwrap_or_default(),
        };
        for block in blocks {
            if let ContentBlock::ToolCall(call) = block {
                links.push(Link::Open {
                    row: index,
                    id: call.id.clone(),
                });
            }
        }
    }
    links.extend(outputs.iter().map(|output| Link::Output {
        id: output.call.clone(),
        newer: output.newer,
    }));
    links
}

fn cuts(nodes: &[DisplayNode]) -> Vec<usize> {
    let mut cuts = Vec::new();
    let mut calls = HashMap::new();
    let mut last_result = HashMap::new();
    let mut results: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut last_end = None;
    let last_visible = nodes.iter().rposition(|node| node.visible);
    for (at, node) in nodes.iter().enumerate() {
        let mut join = |earlier| {
            while cuts.last().is_some_and(|&cut| cut > earlier) {
                cuts.pop();
            }
        };
        for link in node.links.iter() {
            match link {
                Link::Open { id, .. } => {
                    if let Some((before, false)) = calls.insert(id.as_str(), (at, false)) {
                        join(before);
                    }
                }
                Link::Result { id, finished, .. } => {
                    if let Some((before, _)) = calls.insert(id.as_str(), (at, true)) {
                        join(before);
                    }
                    last_result.insert(id.as_str(), at);
                    if *finished {
                        results.entry(id).or_default().push(at);
                    }
                }
                Link::Output { id, newer } => {
                    if let Some(owner) = results
                        .get(id.as_str())
                        .and_then(|rows| rows.iter().rev().nth(*newer))
                    {
                        join(*owner);
                    }
                }
                // A legacy tool image can be folded into an earlier result.
                Link::Image { id } => {
                    if let Some(&owner) = last_result.get(id.as_str()) {
                        join(owner);
                    }
                }
            }
        }
        if let Some(end) = node.turn.settled() {
            if let Some(before) = last_end.filter(|_| end.continues) {
                join(before);
            }
            last_end = Some(at);
            if last_visible.is_some_and(|last| at < last) {
                cuts.push(at + 1);
            }
        }
    }
    cuts
}

impl DisplayPlan {
    pub(crate) fn groups(mut self) -> impl Iterator<Item = anyhow::Result<DisplayRows>> {
        let mut groups = Vec::new();
        // Only a whole branch needs streaming. An incremental save must read
        // its entire suffix before it can advance the live mapper's cursor.
        let boundaries = if self.suffix {
            Vec::new()
        } else {
            cuts(&self.nodes)
        };
        for at in boundaries.into_iter().rev() {
            groups.push(DisplayPlan {
                nodes: self.nodes.split_off(at),
                after: None,
                suffix: false,
            });
        }
        groups.push(self);
        let mut reader = RecordReader::default();
        groups
            .into_iter()
            .enumerate()
            .rev()
            .map(move |(index, plan)| {
                let mut rows = plan.settled_with(&mut reader)?;
                rows.final_group = index == 0;
                Ok(rows)
            })
    }
}

#[cfg(test)]
#[path = "tree_groups_tests.rs"]
mod tests;
