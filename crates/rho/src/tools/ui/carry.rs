//! What an event brings of a surface's controls. It carries a control when
//! its context or its message binds the control's place, one above it, or a
//! part of it, or names such a place in a text.

use rho_a2ui::{parse_template, resolve_path, Event, Expr, Pointer, Resolved, Scope};
use serde_json::{Map, Value};

/// What an event brought.
pub(super) struct Sent<'a> {
    /// The value of each binding, in the order they are to be written.
    pub(super) values: Vec<(Pointer, Value)>,
    /// What calls, such as a text template, made of the values they read.
    pub(super) texts: Vec<Told<'a>>,
}

/// A text that an event brought, in place of the values it is made of.
pub(super) struct Told<'a> {
    pub(super) call: &'a Expr,
    pub(super) reads: Reads,
    pub(super) text: String,
}

impl<'a> Sent<'a> {
    /// Reads `action`, which `event` sent from `scope` on a surface whose
    /// controls are at `controls`.
    pub(super) fn read(
        event: &'a Event,
        action: &Map<String, Value>,
        scope: &Scope,
        controls: &[&Pointer],
    ) -> Self {
        let mut sent = Self {
            values: Vec::new(),
            texts: Vec::new(),
        };
        if let (Some(message), Some(value)) = (&event.user_message, action.get("userMessage")) {
            let written = match message {
                Expr::Path(path) => {
                    pointer(path, scope).and_then(|at| written(value, &at, controls))
                }
                _ => None,
            };
            sent.add(message, written.as_ref().unwrap_or(value), scope);
        }
        // After the message, as the context's values are the exact ones.
        if let Some(context) = action.get("context") {
            sent.add(&event.context, context, scope);
        }
        sent
    }

    fn add(&mut self, expr: &'a Expr, value: &Value, scope: &Scope) {
        match expr {
            Expr::Path(path) => {
                let at = pointer(path, scope);
                self.values.extend(at.map(|at| (at, value.clone())));
            }
            Expr::Object(fields) => {
                for (key, field) in fields {
                    if let Some(value) = value.get(key) {
                        self.add(field, value, scope);
                    }
                }
            }
            Expr::List(items) => {
                for (index, item) in items.iter().enumerate() {
                    if let Some(value) = value.get(index) {
                        self.add(item, value, scope);
                    }
                }
            }
            Expr::Call(_) => {
                if let Value::String(_) | Value::Number(_) = value {
                    self.texts.push(Told {
                        call: expr,
                        reads: Reads::of(expr, scope),
                        text: text(value.clone()),
                    });
                }
            }
            Expr::Literal(_) => {}
        }
    }

    /// Whether it brought a value for the control at `at`.
    pub(super) fn brings(&self, at: &Pointer) -> bool {
        self.values.iter().any(|(path, _)| meet(path, at))
    }
}

/// The value at `at` that a message bound to it writes as JSON, as a message
/// is text: a list, a tick, or an object that holds a control. Text that a
/// user typed may look like an object too.
fn written(message: &Value, at: &Pointer, controls: &[&Pointer]) -> Option<Value> {
    let value = serde_json::from_str(message.as_str()?).ok()?;
    match value {
        Value::Array(_) | Value::Bool(_) => Some(value),
        Value::Object(_) => controls
            .iter()
            .any(|control| is_above(at, control))
            .then_some(value),
        Value::Null | Value::Number(_) | Value::String(_) => None,
    }
}

/// The places an expression reads.
#[derive(Default)]
pub(super) struct Reads {
    paths: Vec<Pointer>,
    /// It also reads what a template that the surface's data holds names,
    /// which could be anything.
    pub(super) unknown: bool,
}

impl Reads {
    pub(super) fn of(expr: &Expr, scope: &Scope) -> Self {
        let mut reads = Self::default();
        let mut pending = vec![expr.clone()];
        while let Some(expr) = pending.pop() {
            match expr {
                Expr::Literal(_) => {}
                Expr::Path(path) => reads.paths.extend(pointer(&path, scope)),
                Expr::List(items) => pending.extend(items),
                Expr::Object(members) => pending.extend(members.into_values()),
                Expr::Call(call) => {
                    if call.name == "formatString" {
                        match call.args.get("value") {
                            Some(Expr::Literal(Value::String(template))) => {
                                pending.extend(parse_template(template).unwrap_or_default());
                            }
                            Some(Expr::Literal(_)) | None => {}
                            Some(_) => reads.unknown = true,
                        }
                    }
                    pending.extend(call.args.into_values());
                }
            }
        }
        reads
    }

    /// All that `event`, sent from `scope`, reads.
    pub(super) fn of_event(event: &Event, scope: &Scope) -> Self {
        let mut reads = Self::of(&event.context, scope);
        if let Some(message) = &event.user_message {
            let more = Self::of(message, scope);
            reads.paths.extend(more.paths);
            reads.unknown |= more.unknown;
        }
        reads
    }

    /// Whether it reads the place `at`, one above it, or a part of it.
    pub(super) fn reach(&self, at: &Pointer) -> bool {
        self.paths.iter().any(|path| meet(path, at))
    }

    /// Whether the two read a place in common.
    pub(super) fn share(&self, other: &Self) -> bool {
        other.paths.iter().any(|path| self.reach(path))
    }
}

/// Whether one of the places holds the other.
fn meet(one: &Pointer, other: &Pointer) -> bool {
    one.is_prefix_of(other) || other.is_prefix_of(one)
}

/// Whether what `outer` holds has `inner` as a part.
pub(super) fn is_above(outer: &Pointer, inner: &Pointer) -> bool {
    outer != inner && outer.is_prefix_of(inner)
}

/// Whether an event's context says something of its own beside the values it
/// carries, as `{choice: "merge", note: $/note}` does: its button is one of
/// several choices.
pub(super) fn says_more(context: &Expr) -> bool {
    match context {
        Expr::Object(fields) => fields.values().any(says_more),
        // An event without a context has an empty one.
        Expr::Literal(value) => value.as_object().is_none_or(|fields| !fields.is_empty()),
        Expr::List(items) => items.iter().any(says_more),
        Expr::Path(_) | Expr::Call(_) => false,
    }
}

/// Where `path` leads from `scope`.
pub(super) fn pointer(path: &str, scope: &Scope) -> Option<Pointer> {
    Pointer::parse(&resolve_path(path, Some(scope.path()))).ok()
}

/// `value` as a client writes it.
pub(super) fn text(value: Value) -> String {
    Resolved::Value(value).text().unwrap_or_default()
}
