//! What a load of a saved session restores, normalized for what older
//! releases saved: its model history and its display rows, each closing the
//! tool calls that never got a result.

use rho_providers::model::{ContentBlock, Message, ToolResult};

use super::{
    persistence::{parse_timestamp, StoredDisplayMessage},
    settled_turn::close_turns,
    tree::{DisplayRowOrigin, NodeId, ProjectedMessage, RestoredNode, SessionTree},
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
        .map(|row| projected(tree, row))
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
            output: None,
            settled: None,
        },
    );
    close_turns(&mut messages, tree, last)?;
    Ok(messages)
}

/// The row saved at `origin` in `tree`, as a load replays it.
fn projected(
    tree: &SessionTree,
    (origin, row): (DisplayRowOrigin, StoredDisplayMessage),
) -> ProjectedMessage {
    ProjectedMessage {
        turn_end: tree.node(&origin.node).and_then(RestoredNode::turn_end),
        in_turn: tree
            .node(&origin.node)
            .is_some_and(|node| node.turn().in_turn()),
        origin: Some(origin),
        saved_at: parse_timestamp(&row.timestamp).map(|secs| secs.saturating_mul(1000)),
        message: row.message,
        key: row.key,
        subagent: row.subagent,
        message_origin: row.message_origin,
        output: row.output,
        settled: None,
    }
}

/// The rows of `tree`'s active branch after the one saved at `after`, or all
/// of them. Visits only the nodes saved since that row.
pub(crate) fn display_rows_after(
    tree: &SessionTree,
    after: Option<&DisplayRowOrigin>,
) -> anyhow::Result<Vec<ProjectedMessage>> {
    let mut nodes = Vec::new();
    let mut next = tree.active_leaf_id();
    while let Some(id) = next {
        let node = tree
            .node(id)
            .ok_or_else(|| anyhow::anyhow!("session tree is missing node '{id}'"))?;
        nodes.push(node);
        next = node
            .parent_id()
            .filter(|_| after.is_none_or(|after| after.node != *id));
    }
    nodes.reverse();
    let mut rows = SessionTree::rows_of(nodes);
    if let Some(after) = after {
        let read = rows.iter().position(|(origin, _)| origin == after);
        let read =
            read.ok_or_else(|| anyhow::anyhow!("the session's branch moved off its rows"))?;
        rows.drain(..=read);
    }
    Ok(rows.into_iter().map(|row| projected(tree, row)).collect())
}

/// Where the last row of `tree`'s active branch was saved.
pub(crate) fn last_display_row(tree: &SessionTree) -> anyhow::Result<Option<DisplayRowOrigin>> {
    let mut next = tree.active_leaf_id();
    while let Some(node) = next.and_then(|id| tree.node(id)) {
        if let Some((origin, _)) = SessionTree::rows_of(vec![node]).pop() {
            return Ok(Some(origin));
        }
        next = node.parent_id();
    }
    Ok(None)
}

/// Whether one of `rows` calls a tool whose result is not among those after
/// it: a load would close the call as interrupted.
pub(crate) fn leaves_call_open(rows: &[ProjectedMessage]) -> bool {
    let mut answered = std::collections::HashSet::new();
    rows.iter().rev().any(|row| {
        if let Message::ToolResult(result) = &row.message {
            answered.insert(result.id.as_str());
        }
        completed_tool_call_ids(&row.message).any(|id| !answered.contains(id))
    })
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
