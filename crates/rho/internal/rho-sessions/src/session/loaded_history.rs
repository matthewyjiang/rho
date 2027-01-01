//! What a load of a saved session restores, normalized for what older
//! releases saved: its model history and its display rows, each closing the
//! tool calls that never got a result.

use rho_providers::model::{ContentBlock, Message, ToolResult};

use super::{
    persistence::{parse_timestamp, StoredDisplayMessage},
    settled_turn::close_turns,
    tree::{
        DisplayRowOrigin, LoadedNode, MessageKey, NodeId, ProjectedMessage, RestoredNode,
        SessionTree,
    },
};

/// The active leaf's model history, with placeholders for interrupted tool
/// calls.
pub(in crate::session) fn history_from_tree(tree: &SessionTree) -> anyhow::Result<Vec<Message>> {
    if tree.active_leaf_id().is_none() {
        return Ok(Vec::new());
    }
    let state = tree.active_state().expect("active leaf has restored state");
    Ok(insert_interrupted_tool_placeholders(state.model.clone()))
}

/// The display transcript a load of the active leaf replays, with where each
/// row was saved.
pub(in crate::session) fn active_display_from_tree(
    tree: &SessionTree,
) -> anyhow::Result<Vec<ProjectedMessage>> {
    match tree.active_leaf_id() {
        Some(leaf) => display_through(tree, leaf),
        None => Ok(Vec::new()),
    }
}

/// The rows a transcript shows along the branch from the root through node
/// `last`, as [`active_display_from_tree`] shows the active one.
pub(in crate::session) fn display_through(
    tree: &SessionTree,
    last: &NodeId,
) -> anyhow::Result<Vec<ProjectedMessage>> {
    let mut messages: Vec<_> = tree
        .projected_display_rows(last)?
        .into_iter()
        .map(|(origin, row)| ProjectedMessage {
            turn_end: tree.node(&origin.node).and_then(RestoredNode::turn_end),
            in_turn: tree
                .node(&origin.node)
                .is_some_and(|node| node.turn().in_turn()),
            ..projected_row(origin, row)
        })
        .collect();
    normalize_loaded_history_by(
        &mut messages,
        |projected| &mut projected.message,
        |_source, result| ProjectedMessage {
            origin: None,
            message: Message::ToolResult(result.into()),
            saved_at: None,
            key: None,
            turn_end: None,
            in_turn: true,
            subagent: None,
            message_origin: None,
            about: None,
            output: None,
            settled: None,
        },
    );
    close_turns(&mut messages, tree, last)?;
    Ok(messages)
}

/// Unlike a reload, a running turn must not invent results for unfinished
/// calls. Keep the whole group live until its results have been saved.
impl super::TreeReader {
    pub(crate) fn before_reply(
        &self,
        after: Option<&DisplayRowOrigin>,
        reply: &MessageKey,
    ) -> anyhow::Result<Option<Vec<ProjectedMessage>>> {
        self.with_tree(|tree| {
            let Some(leaf) = tree.active_leaf_id() else {
                return Ok(None);
            };
            let mut rows = tree.project_since(leaf, after)?;
            let Some(end) = rows
                .iter()
                .position(|(_, row)| row.key.as_ref() == Some(reply))
            else {
                return Ok(None);
            };
            rows.truncate(end);
            let mut results = std::collections::HashSet::new();
            for (_, row) in rows.iter().rev() {
                if let Message::ToolResult(result) = &row.message {
                    results.insert(result.id.as_str());
                } else if completed_tool_call_ids(&row.message).any(|id| !results.remove(id)) {
                    return Ok(None);
                }
            }
            Ok(Some(
                rows.into_iter()
                    .map(|(origin, row)| ProjectedMessage {
                        in_turn: true,
                        ..projected_row(origin, row)
                    })
                    .collect(),
            ))
        })
        .map(Option::flatten)
    }
}

/// The rows saved in `node` alone, without what the nodes around it add.
pub(super) fn projected(node: &LoadedNode) -> Vec<ProjectedMessage> {
    let rows = node.display_messages.iter().cloned().enumerate();
    rows.map(|(row, message)| {
        let node = node.id.clone();
        projected_row(DisplayRowOrigin { node, row }, message)
    })
    .collect()
}

fn projected_row(origin: DisplayRowOrigin, row: StoredDisplayMessage) -> ProjectedMessage {
    ProjectedMessage {
        turn_end: None,
        in_turn: false,
        origin: Some(origin),
        saved_at: parse_timestamp(&row.timestamp).map(|secs| secs.saturating_mul(1000)),
        message: row.message,
        key: row.key,
        subagent: row.subagent,
        message_origin: row.message_origin,
        about: row.about,
        output: row.output,
        settled: None,
    }
}

pub(super) fn completed_tool_call_ids(message: &Message) -> impl Iterator<Item = &str> {
    message
        .completed_assistant_content()
        .into_iter()
        .flatten()
        .filter_map(|block| match block {
            ContentBlock::ToolCall(call) => Some(call.id.as_str()),
            ContentBlock::Text(_) | ContentBlock::Image(_) => None,
        })
}

/// Loaded model history; see [`normalize_loaded_history_by`].
pub(crate) fn insert_interrupted_tool_placeholders(mut messages: Vec<Message>) -> Vec<Message> {
    normalize_loaded_history_by(
        &mut messages,
        |message| message,
        |_source, result| Message::ToolResult(result.into()),
    );
    messages
}

/// Loaded display history; see [`normalize_loaded_history_by`].
pub(crate) fn insert_interrupted_display_placeholders(
    mut messages: Vec<StoredDisplayMessage>,
) -> Vec<StoredDisplayMessage> {
    normalize_loaded_history_by(
        &mut messages,
        |stored| &mut stored.message,
        |source, result| {
            StoredDisplayMessage::new(source.timestamp.clone(), Message::ToolResult(result.into()))
        },
    );
    messages
}

/// Load-time normalization shared by model and display history: moves rho
/// 2.x tool-image user messages onto their results, then closes tool calls
/// that never got a result with a failed placeholder.
fn normalize_loaded_history_by<T>(
    messages: &mut Vec<T>,
    message: impl Fn(&mut T) -> &mut Message,
    make_placeholder: impl Fn(&T, ToolResult) -> T,
) {
    rho_sdk::model::attach_legacy_tool_images(messages, &message);
    // Only real results later in the original sequence can satisfy a call.
    // A reverse pass avoids scanning and shifting the suffix for every gap.
    let mut answered = std::collections::HashSet::new();
    let mut gaps = Vec::new();
    for (index, item) in messages.iter_mut().enumerate().rev() {
        let row = message(item);
        if let Message::ToolResult(result) = row {
            answered.insert(result.id.clone());
            continue;
        }
        let missing = completed_tool_call_ids(row)
            .filter(|id| !answered.contains(*id))
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>();
        if !missing.is_empty() {
            gaps.push((index, missing));
        }
    }
    if gaps.is_empty() {
        return;
    }
    let original = std::mem::take(messages);
    messages.reserve(original.len());
    for (index, item) in original.into_iter().enumerate() {
        let source = messages.len();
        messages.push(item);
        if let Some((_, ids)) = gaps.pop_if(|(at, _)| *at == index) {
            for id in ids {
                let placeholder = make_placeholder(&messages[source], ToolResult::interrupted(id));
                messages.push(placeholder);
            }
        }
    }
}
