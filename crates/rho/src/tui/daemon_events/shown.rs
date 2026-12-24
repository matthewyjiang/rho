//! What the transcript shows for wire values that need no session state.

use rho_protocol::{ContentBlock, PlanEntry, PlanStatus};

use crate::tools::todo::{TodoItem, TodoList, TodoStatus};

/// A user message's blocks as the transcript shows them, one per line.
pub(super) fn user_text(content: &[ContentBlock]) -> String {
    content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.clone()),
            ContentBlock::Image { mime_type, .. } => Some(format!("[image: {mime_type}]")),
            // As saved: the resource fenced in the text the model saw.
            ContentBlock::Resource { text, .. } => Some(text.clone()),
            ContentBlock::ResourceLink { name, uri, .. } => Some(format!("[{name}: {uri}]")),
            // Only a prompt carries context; a user message never holds it.
            ContentBlock::Context { .. } => None,
            // `Unknown`, or a block a newer daemon sends.
            _ => None,
        })
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The plan as the TUI's checklist; `None` while it is empty.
pub(super) fn todo_list(entries: &[PlanEntry]) -> Option<TodoList> {
    let todos: Vec<_> = entries
        .iter()
        .map(|entry| TodoItem {
            content: entry.content.clone(),
            status: match entry.status {
                PlanStatus::Pending => TodoStatus::Pending,
                PlanStatus::InProgress => TodoStatus::InProgress,
                PlanStatus::Completed => TodoStatus::Completed,
                // `Unknown`, or a status a newer daemon sends.
                _ => TodoStatus::Pending,
            },
        })
        .collect();
    (!todos.is_empty()).then_some(TodoList { todos })
}

/// A card shown outside the conversation, as a notice: its title, then its
/// body.
pub(super) fn card_text(title: String, plain: &str) -> String {
    let body = plain.trim();
    if body.is_empty() {
        title
    } else {
        format!("{title}\n{body}")
    }
}
