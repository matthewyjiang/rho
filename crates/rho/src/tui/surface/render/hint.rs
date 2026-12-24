//! The keys that apply where the keyboard is.

use std::borrow::Cow;

use super::{Button, Control, Keyboard, Node, Painter};
use crate::tui::surface::list::{ListRow, ListView};

impl Painter<'_> {
    pub(super) fn hint(&self) -> Option<Cow<'static, str>> {
        let index = match &self.view.keyboard {
            Keyboard::Away { reachable: false } => return None,
            Keyboard::Away { reachable: true } => return Some("Alt+U interact".into()),
            Keyboard::On {
                editing: Some(_), ..
            } => return Some("Enter/Esc done".into()),
            Keyboard::On { index, .. } => *index,
        };
        Some(
            match self.view.tree.focusables.get(index)?.control {
                Control::Field { .. } => "Tab move  Enter edit  Esc leave",
                Control::Slider { .. } | Control::Tabs { .. } => {
                    "Tab move  Left/Right change  Esc leave"
                }
                Control::Collapsible { open: true } => "Tab move  Enter collapse  Esc leave",
                Control::Collapsible { open: false } => "Tab move  Enter expand  Esc leave",
                Control::Button(Button::Sent | Button::Locked)
                | Control::Answer { action: None, .. } => "Answer sent  Tab move  Esc leave",
                Control::List => {
                    let list = find_list(&self.view.tree.root, index)?;
                    return Some(list_hint(list).into());
                }
                Control::Answer { .. } => "Tab move  Enter answer  Esc back to the list",
                Control::Button(_)
                | Control::Modal
                | Control::CheckBox { .. }
                | Control::Choice { .. } => "Tab move  Enter select  Esc leave",
            }
            .into(),
        )
    }
}

fn list_hint(view: &ListView) -> String {
    if view.menu.is_some() {
        return "Up/Down move  Enter pick  x clear  Esc done".to_owned();
    }
    let head = &view.head;
    if head.caret.is_some() {
        return "Enter/Esc done".to_owned();
    }
    let mut keys = vec!["Up/Down move"];
    let row = view.cursor.and_then(|cursor| view.rows.get(cursor));
    match row {
        Some(ListRow::Item { open, row, .. }) => {
            keys.push(if *open { "Left close" } else { "Right open" });
            if row.ask.is_some() {
                keys.push("Tab answer");
            }
        }
        Some(ListRow::Heading { folded, .. }) => {
            keys.push(if *folded { "Right unfold" } else { "Left fold" });
        }
        Some(ListRow::Asks { .. }) => keys.push("Enter show"),
        None => {}
    }
    let agent = matches!(row, Some(ListRow::Item { row, .. }) if row.agent.is_some());
    if agent && view.opens_agents {
        keys.push("Enter agent");
    }
    if head.searches {
        keys.push("/ search");
    }
    keys.extend(["f filter", "g group", "s sort"]);
    if head.narrowed {
        keys.push("x clear");
    }
    if head.unseen.new + head.unseen.moved > 0 {
        keys.push("n show new");
    }
    keys.push("Esc leave");
    keys.join("  ")
}

/// The list that is control `index`.
fn find_list(node: &Node, index: usize) -> Option<&ListView> {
    match node {
        Node::List { focus, view, .. } => (*focus == index).then_some(view),
        Node::Row(children) | Node::Column(children) => {
            children.iter().find_map(|child| find_list(child, index))
        }
        Node::Card(content) => find_list(content, index),
        Node::Tabs { body, .. } => find_list(body.as_deref()?, index),
        Node::Modal { content, .. } | Node::Collapsible { content, .. } => {
            find_list(content.as_deref()?, index)
        }
        Node::Text { .. }
        | Node::Icon(_)
        | Node::Media { .. }
        | Node::Divider
        | Node::Button { .. }
        | Node::CheckBox { .. }
        | Node::Field { .. }
        | Node::Choices { .. }
        | Node::Slider { .. }
        | Node::Facts(_)
        | Node::Placeholder(_) => None,
    }
}
