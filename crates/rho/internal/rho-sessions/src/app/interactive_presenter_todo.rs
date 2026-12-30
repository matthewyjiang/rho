//! Native checklist cards. A call that replaces the list has it in its
//! arguments. For one that changes single items, the finished card shows the
//! whole list after it, which the call's output and the saved session keep
//! beside its text; until then the card shows the changes.

use rho_protocol::display::{ToolCard, ToolCardStatus, ToolFamily, ToolHeader};

use crate::{
    presentation::checklist::{push_checklist_facts, ChecklistStatus},
    tools::todo::UpdateStatus,
};

pub(super) fn card(arguments: &serde_json::Value, status: ToolCardStatus) -> ToolCard {
    let mut card = ToolCard::new(status, ToolFamily::Form, ToolHeader::call("todo", None));
    for (items, text) in [("todos", "content"), ("update", "item"), ("add", "content")] {
        let items = arguments.get(items).and_then(serde_json::Value::as_array);
        // Repaired streaming JSON can contain a trailing item without content or
        // a complete status. Project usable items independently so that fragment
        // never hides preceding items. Execution validation stays in the tool.
        push_checklist_facts(
            &mut card,
            items.into_iter().flatten().filter_map(|todo| {
                let content = todo.get(text)?.as_str()?;
                if content.trim().is_empty() {
                    return None;
                }
                let status = serde_json::from_value(todo.get("status")?.clone()).ok()?;
                let status = match status {
                    UpdateStatus::Pending => ChecklistStatus::Pending,
                    UpdateStatus::InProgress => ChecklistStatus::InProgress,
                    UpdateStatus::Completed => ChecklistStatus::Completed,
                    UpdateStatus::Removed => ChecklistStatus::Removed,
                };
                Some((content, status))
            }),
        );
    }
    card
}

/// `data` is the whole list after a call that changed single items of it.
pub(super) fn finished_card(
    arguments: &serde_json::Value,
    content: &str,
    ok: bool,
    data: Option<&serde_json::Value>,
) -> ToolCard {
    if ok {
        return card(data.unwrap_or(arguments), ToolCardStatus::Ok);
    }
    // A rejected proposal is not the checklist, and its error must remain
    // visible even when the generic card renderer collapses long output.
    let mut card = ToolCard::new(
        ToolCardStatus::Error,
        ToolFamily::Form,
        ToolHeader::call("todo", None),
    );
    super::format::push_error_output(&mut card, content);
    card
}
