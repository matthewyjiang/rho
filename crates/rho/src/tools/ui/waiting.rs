//! What on a session's surfaces waits for the person: each part the agent
//! marked with `waits`, and each `ui` call that waits for an action on a
//! surface with no such part left.
//!
//! It is counted from the surfaces as they are, never kept apart from them,
//! so an item goes with the part that shows it. All that is kept is what
//! the person answered: acting inside a part answers it at once, until the
//! turn that took the action ends. If the part is still there then, it
//! waits again. The session's job hears every count ([`SurfaceHost::follow`])
//! and knows which items are new (`app::daemon_host::jobs`'s
//! `registry_waiting.rs`).

use std::collections::HashSet;

use rho_a2ui::{Catalog, Resolved, Scope};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::{children, State, SurfaceHost, MAX_RESOLVED};

/// The component of [`Catalog::rho`] an agent marks as waiting, with its
/// `waits`.
const MARKABLE: &str = "Collapsible";

/// Which item it is, in a session, for as long as the session lives: the
/// surface and the component's id, so writing the part again, as after a
/// compaction, or replaying it, as after a restart, gives the same one. A
/// component in a template shows once for each item of a list, and each
/// counts, told apart by its place in the list: the third is the third
/// whatever it says. A waiting call is its surface and its own id.
///
/// Kept as a digest of fixed length, since an agent's ids have none.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct WaitingItemId(String);

impl WaitingItemId {
    fn part(surface: &str, component: &str, scope: &Scope) -> Self {
        Self::digest(["part", surface, component, scope.path()])
    }

    pub(super) fn call(surface: &str, call_id: &str) -> Self {
        Self::digest(["call", surface, call_id, ""])
    }

    fn digest(names: [&str; 4]) -> Self {
        let mut hash = Sha256::new();
        for name in names {
            hash.update(name.as_bytes());
            hash.update([0]);
        }
        let digest = hash.finalize();
        Self(digest[..8].iter().map(|b| format!("{b:02x}")).collect())
    }

    #[cfg(test)]
    pub(crate) fn for_tests(name: &str) -> Self {
        Self(name.to_owned())
    }
}

/// One thing that waits for the person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WaitingItem {
    pub(crate) id: WaitingItemId,
    /// The part's title as the agent wrote it; `None` for a waiting call.
    pub(crate) title: Option<String>,
}

/// Why the items are told, which says what one not told before is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    /// The session is at work: the item began to wait now.
    New,
    /// The session was opened, or its conversation moved: the item was
    /// there, in the conversation it shows now.
    Again,
}

/// Hears everything that waits, in the order the surfaces show it, each
/// time it may have changed. Called under the host's lock, so the last it
/// heard is how the surfaces are: it must not call the host.
type Follower = Box<dyn Fn(&[WaitingItem], Found) + Send + Sync>;

/// What the host keeps of what waits.
#[derive(Default)]
pub(super) struct Marks {
    /// The parts the person answered that may still be on their surfaces.
    answered: HashSet<WaitingItemId>,
    follower: Option<Follower>,
}

impl Marks {
    /// The surfaces were forgotten.
    pub(super) fn reset(&mut self) {
        self.answered.clear();
    }
}

/// A marked part of a surface.
struct Part {
    item: WaitingItem,
    /// The ids of the components in it, its own included, but not of those
    /// in a marked part inside it.
    holds: HashSet<String>,
}

impl SurfaceHost {
    /// Tells `follower` what waits each time that may have changed, from
    /// the next change on.
    pub(crate) fn follow(&self, follower: impl Fn(&[WaitingItem], Found) + Send + Sync + 'static) {
        self.state().marks.follower = Some(Box::new(follower));
    }

    /// Tells the follower what waits now. Call it once a change is whole:
    /// a replay shows a session's calls one by one, and only what they
    /// leave counts.
    pub(crate) fn tell_waiting(&self, found: Found) {
        self.state().tell(found);
    }

    /// Tells the follower what waits after a call, and returns how much of
    /// it is on `surface`.
    pub(in crate::tools::ui) fn showed(&self, surface: &str) -> usize {
        let state = self.state();
        state.tell(Found::New);
        state.waiting_on(surface).len()
    }

    /// A turn ended: what the person answered and is still on its surface
    /// waits again, but for an answer the turn did not take, which the next
    /// one does.
    pub(crate) fn turn_ended(&self) {
        let mut state = self.state();
        if state.marks.answered.is_empty() {
            return;
        }
        let untaken: HashSet<WaitingItemId> = state
            .actions
            .iter()
            .filter_map(|action| {
                let source = source_of(action.action.as_object()?)?;
                Some(
                    state
                        .parts(&action.surface)
                        .into_iter()
                        .filter(move |part| part.holds.contains(source)),
                )
            })
            .flatten()
            .map(|part| part.item.id)
            .collect();
        state.marks.answered.retain(|id| untaken.contains(id));
        state.tell(Found::New);
    }
}

impl State {
    /// The person did `action` on `surface`: the innermost marked part
    /// around the component that sent it is answered. An action does not
    /// say which item of a template it came from, so there the first that
    /// still waits is taken for it: the count is right, and all of them are
    /// looked at again as the turn ends.
    pub(super) fn answered(&mut self, surface: &str, action: &Map<String, Value>) {
        let Some(source) = source_of(action) else {
            return;
        };
        let answered = self.parts(surface).into_iter().find(|part| {
            part.holds.contains(source) && !self.marks.answered.contains(&part.item.id)
        });
        self.marks
            .answered
            .extend(answered.map(|part| part.item.id));
    }

    pub(super) fn tell(&self, found: Found) {
        let Some(follower) = &self.marks.follower else {
            return;
        };
        let waiting: Vec<WaitingItem> = self
            .processor
            .surfaces()
            .flat_map(|surface| self.waiting_on(surface.id()))
            .collect();
        follower(&waiting, found);
    }

    /// What waits on `surface`.
    fn waiting_on(&self, surface: &str) -> Vec<WaitingItem> {
        let mut waiting: Vec<WaitingItem> = self
            .parts(surface)
            .into_iter()
            .map(|part| part.item)
            .filter(|item| !self.marks.answered.contains(&item.id))
            .collect();
        let call = self.waiting.get(surface);
        if let Some((id, _)) = call.filter(|(_, sender)| !sender.is_closed()) {
            if waiting.is_empty() {
                let id = id.clone();
                waiting.push(WaitingItem { id, title: None });
            }
        }
        waiting
    }

    /// The marked parts of `surface` that a client draws, from its root
    /// down, as far as a call's own check of it goes ([`MAX_RESOLVED`]).
    fn parts(&self, surface: &str) -> Vec<Part> {
        let mut parts: Vec<Part> = Vec::new();
        // Most surfaces have none, and need no walk.
        let markable = self.processor.surface(surface).is_some_and(|shown| {
            let mut components = shown.components().iter();
            components.any(|component| component.kind() == MARKABLE)
        });
        if !markable {
            return parts;
        }
        // Each with the marked part it is in, as an index into `parts`.
        let mut pending = vec![("root".to_owned(), Scope::root(), None)];
        for _ in 0..MAX_RESOLVED {
            let Some((id, scope, mut within)) = pending.pop() else {
                break;
            };
            let Some(component) = self.processor.resolve(surface, &id, &scope) else {
                continue;
            };
            let property = |name: &str| component.properties.get(name);
            let markable =
                component.kind == MARKABLE && component.catalog_id == Catalog::rho().id();
            if markable && property("waits").and_then(Resolved::boolean) == Some(true) {
                let item = WaitingItem {
                    id: WaitingItemId::part(surface, &id, &scope),
                    title: property("title").and_then(Resolved::text),
                };
                // One shown in two places is one item.
                let known = parts.iter().position(|part| part.item.id == item.id);
                within = Some(known.unwrap_or_else(|| {
                    let holds = HashSet::new();
                    parts.push(Part { item, holds });
                    parts.len() - 1
                }));
            }
            if let Some(part) = within {
                parts[part].holds.insert(id);
            }
            let mut inside = Vec::new();
            for property in component.properties.values() {
                children(property, &mut inside);
            }
            // The last pushed is taken first.
            let inside = inside.into_iter().rev();
            pending.extend(inside.map(|(id, scope)| (id, scope, within)));
        }
        parts
    }
}

/// The component that sent `action`, the body of an A2UI `action` message.
fn source_of(action: &Map<String, Value>) -> Option<&str> {
    action.get("sourceComponentId")?.as_str()
}

#[cfg(test)]
#[path = "waiting_tests.rs"]
mod tests;
