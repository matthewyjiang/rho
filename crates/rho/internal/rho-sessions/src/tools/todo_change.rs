//! What one `todo` call asks for: a new list, or changes to single items.

use serde::Deserialize;

use super::{TodoItem, TodoList, TodoStatus};

/// How much of an item's text a result repeats. The call named the item by
/// its beginning, so this much says which one it was.
const SHOWN_CHARS: usize = 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TodoChange {
    Replace(TodoList),
    Items {
        update: Vec<ItemUpdate>,
        add: Vec<TodoItem>,
    },
}

/// The `todo` tool's arguments, as the model writes them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    todos: Option<Vec<TodoItem>>,
    update: Option<Vec<ItemUpdate>>,
    add: Option<Vec<TodoItem>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct ItemUpdate {
    /// The item's text, or a beginning of it that fits no other item.
    item: String,
    status: UpdateStatus,
}

/// What an update makes of an item: a status, or nothing at all.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum UpdateStatus {
    Pending,
    InProgress,
    Completed,
    Removed,
}

impl TodoStatus {
    /// As a call spells it.
    fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
        }
    }
}

impl UpdateStatus {
    /// The status the item has afterwards; `None` once it is removed.
    fn kept(self) -> Option<TodoStatus> {
        match self {
            Self::Pending => Some(TodoStatus::Pending),
            Self::InProgress => Some(TodoStatus::InProgress),
            Self::Completed => Some(TodoStatus::Completed),
            Self::Removed => None,
        }
    }
}

/// A list after single items of it changed, and a line for each of them.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Changed {
    pub(super) list: TodoList,
    pub(super) lines: Vec<String>,
}

impl TodoChange {
    pub(super) fn parse(arguments: serde_json::Value) -> Result<Self, String> {
        let Arguments { todos, update, add } = serde_json::from_value(arguments)
            .map_err(|error| format!("invalid todo arguments: {error}"))?;
        let (update, add) = (update.unwrap_or_default(), add.unwrap_or_default());
        // A call has one of the two, so the number is the item's in the call.
        for (index, item) in todos.iter().flatten().chain(&add).enumerate() {
            if item.content.trim().is_empty() {
                return Err(format!("todo item {} content must not be empty", index + 1));
            }
        }
        match (todos, update.is_empty() && add.is_empty()) {
            (Some(todos), true) => Ok(Self::Replace(TodoList { todos }.within_limit()?)),
            (None, false) => Ok(Self::Items { update, add }),
            (Some(_), false) => Err(
                "todos replaces the whole list, so it can't go with update or add; nothing was changed".into(),
            ),
            (None, true) => {
                Err("give todos for a whole list, or update or add to change items".into())
            }
        }
    }
}

/// `list` with each of `update` applied to the item it names in `list`, then
/// `add` at its end. One that can't be applied fails them all.
pub(super) fn change_items(
    list: &TodoList,
    update: &[ItemUpdate],
    add: &[TodoItem],
) -> Result<Changed, String> {
    let mut items: Vec<_> = list.todos.iter().cloned().map(Some).collect();
    let mut updated = vec![false; items.len()];
    let mut lines = Vec::new();
    for ItemUpdate { item, status } in update {
        let index = find(&list.todos, item)?;
        let found = &list.todos[index].content;
        if std::mem::replace(&mut updated[index], true) {
            return Err(format!("update names {found:?} twice"));
        }
        items[index] = status.kept().map(|status| TodoItem {
            content: found.clone(),
            status,
        });
        lines.push(line(status.kept(), found));
    }
    lines.extend(
        add.iter()
            .map(|item| line(Some(item.status), &item.content)),
    );
    let todos = items.into_iter().flatten().chain(add.iter().cloned());
    let list = TodoList {
        todos: todos.collect(),
    }
    .within_limit()?;
    Ok(Changed { list, lines })
}

/// The one item `asked` names: the item with that text, else the one that
/// begins with it.
fn find(todos: &[TodoItem], asked: &str) -> Result<usize, String> {
    let asked = asked.trim();
    if asked.is_empty() {
        return Err("update item must not be empty".into());
    }
    let texts = || todos.iter().map(|todo| todo.content.trim()).enumerate();
    let mut found: Vec<_> = texts().filter(|(_, text)| *text == asked).collect();
    if found.is_empty() {
        found = texts()
            .filter(|(_, text)| text.starts_with(asked))
            .collect();
    }
    match found[..] {
        [(index, _)] => Ok(index),
        [] if todos.is_empty() => Err(format!(
            "no todo item begins with {asked:?}: the list is empty"
        )),
        [] => Err(format!(
            "no todo item begins with {asked:?}. The items are:{}",
            listing(todos)
        )),
        _ => Err(format!(
            "{} todo items begin with {asked:?}. Name one by more of its text, or replace the list with todos:{}",
            found.len(),
            listing(found.iter().map(|(index, _)| &todos[*index]))
        )),
    }
}

/// Each of `items` on a line of its own, with its status.
fn listing<'a>(items: impl IntoIterator<Item = &'a TodoItem>) -> String {
    items
        .into_iter()
        .map(|TodoItem { content, status }| format!("\n- {}: {content:?}", status.name()))
        .collect()
}

/// A changed item in one short line; `status` is `None` for a removed one.
fn line(status: Option<TodoStatus>, content: &str) -> String {
    let status = status.map_or("removed", TodoStatus::name);
    let first = content.trim().lines().next().unwrap_or_default();
    let mut shown: String = first.chars().take(SHOWN_CHARS).collect();
    if shown.len() < content.trim().len() {
        shown.push('…');
    }
    format!("{status}: {shown}")
}

#[cfg(test)]
#[path = "todo_change_tests.rs"]
mod tests;
