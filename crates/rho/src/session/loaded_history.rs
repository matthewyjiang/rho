//! What a load of a saved session restores, normalized for what older
//! releases saved: its model history and its display rows, each closing the
//! tool calls that never got a result.

use rho_providers::model::{ContentBlock, Message, ToolResult};

use super::{
    persistence::{parse_timestamp, StoredDisplayMessage},
    tree::{NodeId, ProjectedMessage, RestoredNode, SessionTree},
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
    let mut messages = tree
        .projected_display_rows(last)?
        .into_iter()
        .map(|(origin, row)| ProjectedMessage {
            turn_end: tree.node(&origin.node).and_then(RestoredNode::turn_end),
            origin: Some(origin),
            saved_at: parse_timestamp(&row.timestamp).map(|secs| secs.saturating_mul(1000)),
            message: row.message,
            key: row.key,
            subagent: row.subagent,
            message_origin: row.message_origin,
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
            subagent: None,
            message_origin: None,
        },
    );
    Ok(messages)
}

fn completed_tool_call_ids(message: &Message) -> Vec<&str> {
    let Some(blocks) = message.completed_assistant_content() else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolCall(call) => Some(call.id.as_str()),
            ContentBlock::Text(_) | ContentBlock::Image(_) => None,
        })
        .collect()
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
        |source, result| StoredDisplayMessage {
            timestamp: source.timestamp.clone(),
            message: Message::ToolResult(result.into()),
            key: None,
            subagent: None,
            message_origin: None,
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
    let mut index = 0usize;
    while index < messages.len() {
        let mut remaining: std::collections::BTreeSet<String> =
            completed_tool_call_ids(message(&mut messages[index]))
                .into_iter()
                .map(str::to_owned)
                .collect();
        if remaining.is_empty() {
            index += 1;
            continue;
        }
        for item in &mut messages[index + 1..] {
            let Message::ToolResult(result) = message(item) else {
                continue;
            };
            remaining.remove(&result.id);
            if remaining.is_empty() {
                break;
            }
        }
        if remaining.is_empty() {
            index += 1;
            continue;
        }
        let placeholders = remaining
            .into_iter()
            .map(|id| make_placeholder(&messages[index], ToolResult::interrupted(id)))
            .collect::<Vec<_>>();
        let insert_at = index + 1;
        let added = placeholders.len();
        for (offset, placeholder) in placeholders.into_iter().enumerate() {
            messages.insert(insert_at + offset, placeholder);
        }
        index = insert_at + added;
    }
}
