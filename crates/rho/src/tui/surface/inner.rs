//! What the reader chose inside an item of an `Items`, such as an opened
//! section or a sent answer. It is kept by scope, which is the item's place
//! in the data, so it has to follow the item when that place changes.

use rho_a2ui::{Items, Pointer, Scope, Surface};
use serde_json::Value;

use super::{
    list::List,
    tree::{LocalState, Target},
};

/// One choice, taken out while the data changes.
pub(super) struct Kept {
    list: Target,
    item: String,
    /// Where the item was.
    at: usize,
    target: Target,
    choice: Choice,
}

enum Choice {
    Selection(usize),
    Section(bool),
    Answer {
        button: Target,
        about: Option<Value>,
    },
}

/// What the agent did to the components of a surface.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    Same,
    Changed,
}

/// Takes out of `local` all that was chosen inside an item.
pub(super) fn take(surface: &Surface, local: &mut LocalState) -> Vec<Kept> {
    let lists: Vec<(&Target, &Items)> = local
        .lists
        .iter()
        .map(|(target, list)| (target, list.items()))
        .collect();
    let find = |target: &Target| {
        lists.iter().find_map(|(list, items)| {
            let at = place(&items.spec().list, &target.scope)?;
            Some(((*list).clone(), items.at(at)?.id.clone(), at))
        })
    };
    let mut kept = Vec::new();
    let mut keep = |target: &Target, choice: &dyn Fn(&Scope) -> Choice| {
        let Some((list, item, at)) = find(target) else {
            return true;
        };
        let scope = lists.iter().find(|(own, _)| **own == list);
        let scope = scope
            .map(|(_, items)| items.scope(at))
            .unwrap_or_else(Scope::root);
        kept.push(Kept {
            list,
            item,
            at,
            target: target.clone(),
            choice: choice(&scope),
        });
        false
    };
    let selections = &mut local.selections;
    selections.retain(|target, value| keep(target, &|_| Choice::Selection(*value)));
    let sections = &mut local.sections;
    sections.retain(|target, open| keep(target, &|_| Choice::Section(*open)));
    local.answers.retain(|group, button| {
        keep(group, &|scope| Choice::Answer {
            button: button.clone(),
            about: value(surface, scope).cloned(),
        })
    });
    kept
}

/// Puts back what was chosen in each item that is still there, at its new
/// place. An answer counts only as long as what it was about is the same.
pub(super) fn put_back(kept: Vec<Kept>, surface: &Surface, local: &mut LocalState, layout: Layout) {
    for Kept {
        list,
        item,
        at,
        target,
        choice,
    } in kept
    {
        let Some(items) = local.lists.get(&list).map(List::items) else {
            continue;
        };
        let Some(now) = items.place(&item) else {
            continue;
        };
        if surface.component(&target.component).is_none() {
            continue;
        }
        let (old, new) = (items.scope(at), items.scope(now));
        let target = moved(target, &old, &new);
        match choice {
            Choice::Selection(value) => {
                local.selections.insert(target, value);
            }
            Choice::Section(open) => {
                local.sections.insert(target, open);
            }
            Choice::Answer { button, about } => {
                if layout == Layout::Same && about.as_ref() == value(surface, &new) {
                    local.answers.insert(target, moved(button, &old, &new));
                }
            }
        }
    }
}

/// The item of `items` that `scope` is at or below.
pub(super) fn item<'a>(surface: &'a Surface, items: &Items, scope: &Scope) -> Option<&'a Value> {
    value(surface, &items.scope(place(&items.spec().list, scope)?))
}

fn value<'a>(surface: &'a Surface, scope: &Scope) -> Option<&'a Value> {
    surface.data().get(&Pointer::parse(scope.path()).ok()?)
}

/// The place in `list` that `scope` is at or below.
fn place(list: &Pointer, scope: &Scope) -> Option<usize> {
    let path = Pointer::parse(scope.path()).ok()?;
    if !list.is_prefix_of(&path) {
        return None;
    }
    path.segments().get(list.segments().len())?.parse().ok()
}

fn moved(mut target: Target, old: &Scope, new: &Scope) -> Target {
    let path = target.scope.path();
    if let (Some(rest), Some(index)) = (path.strip_prefix(old.path()), target.scope.index()) {
        let index = if rest.is_empty() {
            new.index().unwrap_or(index)
        } else {
            index
        };
        target.scope = Scope::item(format!("{}{rest}", new.path()), index);
    }
    target
}
