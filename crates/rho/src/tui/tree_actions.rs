use std::collections::HashMap;

use rho_protocol::SessionChange;

use crate::tui::DefaultTerminal;

use crate::session::tree::{NodeId, SessionTreeItem, SessionTreeItemContent};

use super::{
    picker::OverlayChrome, App, ComposerMode, PickerBadge, PickerBadgeTone, PickerItem,
    PickerLayout, UiPicker,
};

/// Columns each branch goes in.
const INDENT: usize = 2;
/// How many branches in a row goes at most; deeper ones line up with it. A
/// 60-column terminal leaves the current row 41 columns past the frame,
/// marker, scrollbar and badge; 8 branches take 16 of them.
const MAX_INDENT: usize = 8;

/// A row of the tree and its place in the outline.
#[derive(Debug, PartialEq, Eq)]
struct OutlineRow {
    item: SessionTreeItem,
    /// How many branches in from the current conversation's line it is.
    indent: usize,
    /// Whether a branch starts at it.
    starts_branch: bool,
}

/// The current conversation down the left, and each branch it left after
/// the row it split from, one further in. A line goes on with the row that
/// follows on the current path or, off it, with the newest; the others start
/// branches, oldest first.
fn outline(items: Vec<SessionTreeItem>) -> Vec<OutlineRow> {
    let mut following: HashMap<Option<NodeId>, Vec<SessionTreeItem>> = HashMap::new();
    let mut outline = Vec::with_capacity(items.len());
    for item in items {
        following.entry(item.parent.clone()).or_default().push(item);
    }
    // Popped from the end, so each row's line goes in before its branches.
    let mut pending = Vec::new();
    let mut follow = |pending: &mut Vec<OutlineRow>, parent: Option<NodeId>, indent| {
        let mut next = following.remove(&parent).unwrap_or_default();
        let on_path = next.iter().position(|item| item.on_active_path);
        let Some(line) = on_path.or(next.len().checked_sub(1)) else {
            return;
        };
        pending.push(OutlineRow {
            item: next.remove(line),
            indent,
            starts_branch: false,
        });
        pending.extend(next.into_iter().rev().map(|item| OutlineRow {
            item,
            indent: indent + 1,
            starts_branch: true,
        }));
    };
    follow(&mut pending, None, 0);
    while let Some(row) = pending.pop() {
        follow(&mut pending, Some(row.item.id.clone()), row.indent);
        outline.push(row);
    }
    outline
}

pub(super) fn tree_picker(items: Vec<SessionTreeItem>) -> UiPicker {
    let rows = outline(items);
    let selected = rows.iter().position(|row| row.item.active).unwrap_or(0);
    let picker_items = rows.iter().map(tree_item).collect();
    let mut picker = UiPicker::tree("Conversation tree", picker_items)
        .with_layout(PickerLayout::Overlay)
        .with_overlay_chrome(OverlayChrome {
            nav_label: " TREE".into(),
            detail_label: None,
            nav_keys_hint: "↑↓ turns".into(),
        })
        .with_confirm_verb("restore");
    picker.selected = selected;
    picker
}

fn tree_item(row: &OutlineRow) -> PickerItem {
    PickerItem {
        badge: row.item.active.then_some(PickerBadge {
            text: "current".into(),
            tone: PickerBadgeTone::Selected,
        }),
        ..PickerItem::new(tree_label(row), row.item.id.to_string())
    }
}

fn tree_preview(item: &SessionTreeItem) -> String {
    match &item.content {
        SessionTreeItemContent::SessionStart => "Session start".into(),
        SessionTreeItemContent::Turn { prompt, .. } => prompt
            .as_ref()
            .and_then(|prompt| prompt.text.clone())
            .unwrap_or_else(|| "turn".into()),
        SessionTreeItemContent::Compaction(facts) => format!(
            "Compacted context ({} → {} messages)",
            facts.previous_messages, facts.current_messages
        ),
    }
}

fn tree_label(row: &OutlineRow) -> String {
    let indent = " ".repeat(INDENT * row.indent.min(MAX_INDENT).saturating_sub(1));
    let connector = match (row.indent, row.starts_branch) {
        (0, _) => "",
        (_, true) => "└ ",
        (_, false) => "  ",
    };
    format!("{indent}{connector}{}", tree_preview(&row.item))
}

impl App {
    pub(super) fn execute_tree_command(&mut self) -> anyhow::Result<()> {
        if self.info.session.no_save {
            self.set_status("conversation tree unavailable with --no-save");
            return Ok(());
        }
        // The daemon holds the session open; its tree is read from the file
        // both share.
        let Some(id) = self.current_session_id() else {
            self.set_status("no active session tree; send a message first");
            return Ok(());
        };
        let items =
            crate::session::Session::tree_by_id(&self.info.runtime.cwd, &id)?.turn_items()?;
        if items.is_empty() {
            self.set_status("this session tree has no turns");
            return Ok(());
        }
        self.input_ui
            .set_composer(ComposerMode::Picker(tree_picker(items)));
        self.set_status("select conversation state");
        Ok(())
    }

    /// The daemon moves the session to the selected node and has every
    /// client replay the conversation as it then stands.
    pub(super) async fn submit_tree_selection(
        &mut self,
        value: &str,
        _terminal: &mut DefaultTerminal,
    ) -> anyhow::Result<()> {
        let target_id = NodeId::from_string(value)?;
        self.input_ui.set_composer(ComposerMode::Input);
        self.configure_daemon(SessionChange::SelectNode {
            node: target_id.to_string(),
        })
    }
}

#[cfg(test)]
#[path = "tree_actions_tests.rs"]
mod tests;
