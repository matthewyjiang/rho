//! The session's checklist as the plan its clients show.

use rho_protocol::{PlanEntry, PlanStatus};

use crate::tools::todo::{TodoItem, TodoList, TodoState, TodoStatus};

/// The session's checklist, and the plan clients last got of it.
pub struct SentPlan {
    todo: TodoState,
    sent: Vec<PlanEntry>,
}

impl SentPlan {
    /// The checklist `todo`, which clients have as it stands.
    pub(crate) fn new(todo: TodoState) -> Self {
        let sent = plan_entries(&todo);
        Self { todo, sent }
    }

    /// The plan, when the checklist changed since clients last got one.
    pub fn change(&mut self) -> Option<Vec<PlanEntry>> {
        let entries = plan_entries(&self.todo);
        if entries == self.sent {
            return None;
        }
        self.sent.clone_from(&entries);
        Some(entries)
    }

    /// Makes `entries`, the plan clients last got, the checklist again.
    pub fn restore(&mut self, entries: Vec<PlanEntry>) {
        let todos = entries
            .iter()
            .map(|entry| TodoItem {
                content: entry.content.clone(),
                status: match entry.status {
                    PlanStatus::InProgress => TodoStatus::InProgress,
                    PlanStatus::Completed => TodoStatus::Completed,
                    // One a newer rho records reads as not started.
                    _ => TodoStatus::Pending,
                },
            })
            .collect();
        self.todo.replace(Some(TodoList { todos }));
        self.sent = entries;
    }
}

/// The session's todo checklist as a plan; empty while there is none.
pub(super) fn plan_entries(todo: &TodoState) -> Vec<PlanEntry> {
    let Some(list) = todo.list() else {
        return Vec::new();
    };
    list.todos
        .iter()
        .map(|item| PlanEntry {
            content: item.content.clone(),
            status: match item.status {
                TodoStatus::Pending => PlanStatus::Pending,
                TodoStatus::InProgress => PlanStatus::InProgress,
                TodoStatus::Completed => PlanStatus::Completed,
            },
        })
        .collect()
}
