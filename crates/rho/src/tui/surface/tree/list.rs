//! An `Items` in the tree: its rows come from the list's own view, and only
//! what a row opens to is built of components.

use std::sync::Arc;

use rho_a2ui::{with_context, Scope};

use super::{Builder, ChildRef, Control, Fact, Focusable, Node, Reach, Target};
use crate::tui::surface::list::ListRow;

impl Builder<'_> {
    /// The component at `target`, if it is one that is read here and never
    /// resolved: resolving one copies all of its data.
    pub(super) fn unresolved(&mut self, target: &Target, depth: usize) -> Option<Node> {
        let surface = self.processor.surface(self.surface)?;
        let id = target.component.as_str();
        Some(match surface.component(id)?.kind() {
            "Facts" => Node::Facts(Fact::read(surface, id, &target.scope)),
            "Items" if self.list.is_none() => self.list(target, depth),
            "Items" => Node::Placeholder("Items".to_owned()),
            _ => return None,
        })
    }

    fn list(&mut self, target: &Target, depth: usize) -> Node {
        let Some(list) = self.local.lists.get(target) else {
            self.missing.push(target.clone());
            return Node::Column(Vec::new());
        };
        let view = list.view();
        let focus = self.focusable(target.clone(), Control::List);
        let mut opened = Vec::new();
        let items = list.items();
        let spec = items.spec();
        self.tells_time |= spec.tells_age();
        self.list = Some(target.clone());
        for (at, row) in view.rows.iter().enumerate() {
            let ListRow::Item {
                row,
                at: Some(place),
                open,
                sent,
                ..
            } = row
            else {
                continue;
            };
            let scope = items.scope(*place);
            self.awake = view.cursor == Some(at);
            let mut answers = Vec::new();
            if let (Some(ask), Some(action)) = (&row.ask, &spec.answer) {
                for option in &ask.options {
                    let ready = sent.is_none();
                    let control = Control::Answer {
                        action: ready.then(|| Box::new(with_context(action, "answer", option))),
                        list: target.clone(),
                        item: row.id.clone(),
                        question: ask.text.clone(),
                        option: option.clone(),
                        sent: sent.as_ref() == Some(option),
                    };
                    let target = Target {
                        component: target.component.clone(),
                        scope: scope.clone(),
                    };
                    answers.push(self.focusable(target, control));
                }
            }
            let details = spec.details.as_ref().filter(|_| *open);
            let details = details.map(|id| self.details(target, id, &scope, depth));
            if !answers.is_empty() || details.is_some() {
                opened.push(Opened {
                    row: at,
                    answers,
                    details,
                });
            }
        }
        self.list = None;
        self.awake = true;
        Node::List {
            focus,
            view: Arc::clone(view),
            opened,
        }
    }

    fn details(&mut self, list: &Target, id: &str, scope: &Scope, depth: usize) -> Node {
        // The item is the group of a button that has none: an answer to one
        // item must not lock another's.
        let parent = self.parent.replace(Target {
            component: list.component.clone(),
            scope: scope.clone(),
        });
        let section = self.section.take();
        let child = ChildRef {
            id: id.to_owned(),
            scope: scope.clone(),
        };
        let node = self.node(&child, depth + 1);
        self.section = section;
        self.parent = parent;
        node
    }

    /// Adds a control that the keyboard reaches from where the builder is.
    pub(super) fn focusable(&mut self, target: Target, control: Control) -> usize {
        let reach = match &self.list {
            None => Reach::Always,
            Some(list) if self.awake => Reach::Inside(list.clone()),
            Some(_) => Reach::Never,
        };
        self.focusables.push(Focusable {
            target,
            control,
            reach,
        });
        self.focusables.len() - 1
    }
}

/// What an item's row shows besides itself.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::tui::surface) struct Opened {
    /// The row, in [`crate::tui::surface::list::ListView::rows`].
    pub(in crate::tui::surface) row: usize,
    /// The answers to its question, as controls.
    pub(in crate::tui::surface) answers: Vec<usize>,
    pub(in crate::tui::surface) details: Option<Node>,
}
