//! What the user entered on the session's surfaces and has not sent.
//!
//! Each input is kept by its surface and its place in the data model. It
//! goes back into a surface that was built anew, and is dropped once
//! - an event carried it and the session took that,
//! - the agent wrote that place or made the surface again, also while nobody
//!   followed the session, or
//! - nothing the surface's root reaches shows it any more.
//!
//! A surface that a whole replay lacks keeps its input: a client that shows no
//! surfaces may have loaded the session, and a later replay has it again.
//!
//! In a list that a template repeats for, a row may stand for another item by
//! then: any change the agent makes to the list drops what its rows hold, as
//! it does their open sections (`reconcile`). A password is never kept.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rho_a2ui::{DataModel, MessageProcessor, Pointer, Resolved, Scope};
use rho_sdk::ToolCallId;
use serde_json::{json, Value};

use super::tree::{self, FieldKind, Target};
use rho_sessions::{
    drafts::{Fingerprint, InputChanges, InputPlace, SurfaceInput},
    tools::ui::surface_children,
};

#[derive(Default)]
pub(super) struct Unsent {
    inputs: BTreeMap<InputPlace, SurfaceInput>,
    /// Places whose input is not saved as it stands.
    changed: BTreeSet<InputPlace>,
    /// The call that made each surface.
    made: HashMap<String, ToolCallId>,
    /// The surfaces found too large to keep input of.
    too_large: BTreeSet<String>,
    /// Whether one was found since the last [`Self::take_too_large`].
    found_too_large: bool,
}

/// A surface has more than [`tree::MAX_NODES`] components, so nothing entered
/// on it is kept: the part not read may hide a password field.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct TooLarge;

impl Unsent {
    /// Inputs saved before, for surfaces that are yet to be built.
    pub(super) fn saved(inputs: BTreeMap<InputPlace, SurfaceInput>) -> Self {
        Self {
            inputs,
            ..Self::default()
        }
    }

    /// `call` made `surface`, in place of any before it.
    pub(super) fn made(&mut self, surface: &str, call: &ToolCallId) {
        self.made.insert(surface.to_owned(), call.clone());
    }

    /// The surfaces something is kept for.
    pub(super) fn surfaces(&self) -> BTreeSet<String> {
        self.inputs.keys().map(|at| at.surface.clone()).collect()
    }

    /// The user entered `value`, in place of what they entered at `path` and
    /// below it. `agent` is the surface's data model as the agent alone wrote
    /// it.
    pub(super) fn enter(&mut self, surface: &str, path: &Pointer, value: Value, agent: &DataModel) {
        self.forget(surface, |entered, _| path.is_prefix_of(entered));
        let place = InputPlace {
            surface: surface.to_owned(),
            path: path.clone(),
        };
        self.changed.insert(place.clone());
        let replaced = written(self.made.get(surface), agent, path);
        self.inputs.insert(place, SurfaceInput { value, replaced });
    }

    pub(super) fn forget(&mut self, surface: &str, gone: impl Fn(&Pointer, &SurfaceInput) -> bool) {
        let Self {
            inputs, changed, ..
        } = self;
        inputs.retain(|place, input| {
            let gone = place.surface == surface && gone(&place.path, input);
            if gone {
                changed.insert(place.clone());
            }
            !gone
        });
    }

    /// Drops what the agent wrote since it was entered. `agent` has the
    /// surfaces as the agent alone wrote them.
    pub(super) fn forget_rewritten(&mut self, surface: &str, agent: &MessageProcessor) {
        let made = self.made.get(surface).cloned();
        let agent = agent.surface(surface);
        self.forget(surface, |path, input| {
            agent.is_none_or(|agent| written(made.as_ref(), agent.data(), path) != input.replaced)
        });
    }

    /// Drops what `surface`, which had every input, holds no more: also a
    /// value the agent set back to what it was.
    pub(super) fn forget_overwritten(&mut self, surface: &str, shown: &MessageProcessor) {
        let built = shown.surface(surface);
        self.forget(surface, |path, input| {
            built.is_none_or(|built| built.data().get(path) != Some(&input.value))
        });
    }

    /// Drops what no control of `surface` shows, and any password.
    pub(super) fn forget_unshown(&mut self, surface: &str, shown: &MessageProcessor) {
        if !self.inputs.keys().any(|place| place.surface == surface) {
            return;
        }
        match Controls::read(shown, surface) {
            Ok(controls) => self.forget(surface, |path, input| {
                controls.shown(path, &input.value).is_none()
            }),
            Err(TooLarge) => {
                self.forget(surface, |_, _| true);
                self.found_too_large(surface);
            }
        }
    }

    fn found_too_large(&mut self, surface: &str) {
        self.found_too_large |= self.too_large.insert(surface.to_owned());
    }

    /// Whether a surface was found too large since the last call. Each one
    /// counts once.
    pub(super) fn take_too_large(&mut self) -> Option<TooLarge> {
        std::mem::take(&mut self.found_too_large).then_some(TooLarge)
    }

    /// Drops what was just entered at `path` if that is, or may be, a
    /// password. Amid a replay nothing else says so: a later call may make the
    /// field plain.
    pub(super) fn forget_password(
        &mut self,
        surface: &str,
        path: &Pointer,
        shown: &MessageProcessor,
    ) {
        match Controls::read(shown, surface) {
            Ok(controls) if !controls.password_at(path) => return,
            Ok(_) => {}
            Err(TooLarge) => self.found_too_large(surface),
        }
        self.forget(surface, |entered, _| entered == path);
    }

    /// Writes what is kept into `surface`, built anew, as far as its controls
    /// show it. One input can bring up the control of another, or more of its
    /// choices, so this goes on until nothing is missing. Returns whether it
    /// wrote any.
    pub(super) fn put_back(&mut self, surface: &str, shown: &mut MessageProcessor) -> bool {
        let mut inputs: Vec<_> = self
            .inputs
            .iter_mut()
            .filter(|(place, _)| place.surface == surface)
            .collect();
        let mut restored = false;
        // Each pass but the last brings up another input.
        for _ in 0..=inputs.len() {
            let (Ok(controls), Some(built)) =
                (Controls::read(shown, surface), shown.surface_mut(surface))
            else {
                return restored;
            };
            let mut wrote = false;
            for (place, input) in &inputs {
                let Some(value) = controls.shown(&place.path, &input.value) else {
                    continue;
                };
                if built.data().get(&place.path) == Some(&value) {
                    continue;
                }
                if let Err(error) = built.set_data(&place.path, value) {
                    tracing::debug!(target: "rho_coding_agent::tui::surface::unsent", %error, "a surface's data model refused what was entered before");
                }
                wrote = true;
            }
            if !wrote {
                break;
            }
            restored = true;
        }
        // Choices no longer offered are gone for good.
        if let Ok(controls) = Controls::read(shown, surface) {
            for (place, input) in &mut inputs {
                match controls.shown(&place.path, &input.value) {
                    Some(value) if value != input.value => {
                        input.value = value;
                        self.changed.insert(place.clone());
                    }
                    Some(_) | None => {}
                }
            }
        }
        restored
    }

    /// What changed since the last call.
    pub(super) fn take_changes(&mut self) -> InputChanges {
        std::mem::take(&mut self.changed)
            .into_iter()
            .map(|place| {
                let entered = self.inputs.get(&place).cloned();
                (place, entered)
            })
            .collect()
    }
}

/// What the agent wrote at `path` of the surface that call `made` made: in a
/// list, the whole outermost one, which says what each row stands for.
fn written(made: Option<&ToolCallId>, agent: &DataModel, path: &Pointer) -> Fingerprint {
    let value = std::iter::successors(path.parent(), Pointer::parent)
        .filter_map(|above| agent.get(&above).filter(|value| value.is_array()))
        .last()
        .or_else(|| agent.get(path));
    Fingerprint::of(&json!([made.map(ToolCallId::as_str), value]))
}

/// The inputs a surface's root reaches, those in closed parts included.
struct Controls(Vec<Control>);

struct Control {
    path: Pointer,
    kind: Kind,
}

enum Kind {
    Password,
    /// Shows these values alone.
    Choice(Vec<Value>),
    Other,
}

impl Controls {
    fn read(processor: &MessageProcessor, surface: &str) -> Result<Self, TooLarge> {
        let mut controls = Vec::new();
        let mut pending = vec![("root".to_owned(), Scope::root())];
        let mut seen = HashSet::new();
        while let Some((component, scope)) = pending.pop() {
            let target = Target { component, scope };
            if !seen.insert(target.clone()) {
                continue;
            }
            if seen.len() > tree::MAX_NODES {
                return Err(TooLarge);
            }
            let Some(resolved) = processor.resolve(surface, &target.component, &target.scope)
            else {
                continue;
            };
            for value in resolved.properties.values() {
                surface_children(value, &mut pending);
            }
            let Some(path) = tree::binding(processor, surface, &target, "value") else {
                continue;
            };
            let property = |name| resolved.properties.get(name).and_then(Resolved::value);
            let kind = match resolved.kind.as_str() {
                "TextField" => {
                    match FieldKind::of_text(property("variant").and_then(Value::as_str)) {
                        FieldKind::Obscured => Kind::Password,
                        FieldKind::Short
                        | FieldKind::Long
                        | FieldKind::Number
                        | FieldKind::DateTime { .. } => Kind::Other,
                    }
                }
                "ChoicePicker" => {
                    let options = property("options").and_then(Value::as_array);
                    let values = options.into_iter().flatten();
                    Kind::Choice(values.filter_map(|o| o.get("value").cloned()).collect())
                }
                _ => Kind::Other,
            };
            controls.push(Control { path, kind });
        }
        Ok(Self(controls))
    }

    /// Whether `path` is that of a password field, a parent or a part of it.
    fn password_at(&self, path: &Pointer) -> bool {
        self.0.iter().any(|control| {
            matches!(control.kind, Kind::Password)
                && (control.path.is_prefix_of(path) || path.is_prefix_of(&control.path))
        })
    }

    /// What the controls at `path` show of `value`: of choices, those that one
    /// of them still offers. `None` if they show nothing of it, or one has a
    /// password there.
    fn shown(&self, path: &Pointer, value: &Value) -> Option<Value> {
        if self.password_at(path) {
            return None;
        }
        let mut pickers = Vec::new();
        for control in self.0.iter().filter(|control| control.path == *path) {
            match &control.kind {
                Kind::Choice(options) => pickers.push(options),
                Kind::Password | Kind::Other => return Some(value.clone()),
            }
        }
        if pickers.is_empty() {
            return None;
        }
        let chosen = value.as_array()?;
        let offered: Vec<_> = chosen
            .iter()
            .filter(|value| pickers.iter().any(|options| options.contains(value)))
            .cloned()
            .collect();
        (chosen.is_empty() || !offered.is_empty()).then_some(Value::Array(offered))
    }
}

#[cfg(test)]
#[path = "unsent_tests.rs"]
mod tests;
