//! What the user answered with an action on a surface, in the words the
//! surface showed them: the transcript's side of the action, whose event only
//! the model reads.
//!
//! It is read once, as the action arrives, so an item the agent removes or
//! renames later keeps the words that were answered. The surface is read as
//! the user had it: its data, with the values the event brought written
//! over it, and without what its password fields hold. Every word comes
//! from that data, so no label, title or second control bound to a
//! password's path can say it either.

use std::collections::{HashMap, HashSet};

use rho_a2ui::{
    resolve_path, Action, ChildList, Component, DataContext, DataModel, Event, Expr, Functions,
    Pointer, Property, Scope, Surface,
};
use serde_json::{Map, Value};

use super::carry::{is_above, pointer, says_more, text, Reads, Sent, Told};
use super::host::MAX_RESOLVED;
use crate::title::plain_line;

/// The component whose title asks what the controls inside it answer.
const SECTION: &str = "Collapsible";

/// One thing the user answered, as plain text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SurfaceAnswer {
    /// One line: the title of the section around the control, else the
    /// control's own label.
    pub(crate) question: Option<String>,
    /// What the user chose or typed, which may run to several lines.
    pub(crate) reply: String,
}

/// A component as the surface draws it: its id, and the item of a list it
/// stands in.
pub(super) type Place = (String, Scope);

/// Where on the surface an action's answers were given, as far as the event
/// tells.
#[derive(Default)]
pub(super) struct Origin {
    /// For each answer a control gave, every control that could have given
    /// it: those that edit its value, or those its text is made of.
    pub(super) controls: Vec<Vec<Place>>,
    /// Every control the event reads, with a value or without.
    pub(super) reads: Vec<Place>,
    /// Whether the event says something beside its controls' values.
    pub(super) says_more: bool,
    /// The buttons that send another event with the same values, as Reject
    /// does beside Approve.
    pub(super) rivals: Vec<Place>,
    /// The button, unless the event doesn't tell which item of a list it
    /// stands in.
    pub(super) button: Option<Place>,
}

/// What `action`, an event `surface` sends, answers, and where: one answer
/// for each control with a value that the event carries, and the pressed
/// button's, where pressing it was a choice. Never without an answer.
pub(super) fn answers(
    surface: &Surface,
    action: &Map<String, Value>,
) -> (Vec<SurfaceAnswer>, Origin) {
    let mut origin = Origin::default();
    let answers = read(surface, action, &mut origin).unwrap_or_else(|| {
        let name = action.get("name").and_then(Value::as_str);
        vec![SurfaceAnswer {
            question: None,
            reply: name.and_then(line).unwrap_or_else(|| "answered".to_owned()),
        }]
    });
    (answers, origin)
}

/// `None` when the surface can't say: it is too large to read whole, or the
/// event doesn't tell which item of a list its button stands in.
fn read(
    surface: &Surface,
    action: &Map<String, Value>,
    origin: &mut Origin,
) -> Option<Vec<SurfaceAnswer>> {
    let source = action.get("sourceComponentId")?.as_str()?;
    let context = action.get("context").unwrap_or(&Value::Null);
    let mut page = Page {
        components: surface
            .components()
            .iter()
            .map(|component| (component.id(), component))
            .collect(),
        data: DataModel::new(surface.data().get(&Pointer::root())?.clone()),
        functions: Functions::basic(),
    };
    let event = event(page.components.get(source).copied()?)?;
    let drawn = page.drawn()?;
    let mut places: Vec<usize> = (0..drawn.len())
        .filter(|place| drawn[*place].component.id() == source)
        .collect();
    if places.len() > 1 {
        places.retain(|place| page.sent(event, context, &drawn[*place].scope, &drawn));
    }
    let scope = &drawn[*places.first()?].scope;
    let reads: Vec<Reads> = places
        .iter()
        .map(|place| Reads::of_event(event, &drawn[*place].scope))
        .collect();
    let read = drawn.iter().filter(|control| {
        let at = control.at.as_ref();
        at.is_some_and(|at| reads.iter().any(|reads| reads.reach(at)))
    });
    origin.reads = read.map(Drawn::place).collect();
    origin.says_more = says_more(&event.context);
    origin.rivals = rivals(&drawn, event, &reads).map(Drawn::place).collect();
    if places.iter().any(|place| drawn[*place].scope != *scope) {
        return page.same_press(&drawn, &places, event);
    }

    let sent = {
        let unreached = page.unreached();
        let controls = drawn.iter().chain(&unreached);
        let controls: Vec<&Pointer> = controls.filter_map(|control| control.at.as_ref()).collect();
        Sent::read(event, action, scope, &controls)
    };
    page.enter(&drawn, &sent);
    let drawn = page.drawn()?;
    let passwords = page.take_passwords(&drawn);

    // By the place among what is drawn of the control each one answers.
    let mut answers: Vec<(usize, SurfaceAnswer)> = Vec::new();
    let mut answered = HashSet::new();
    for (index, control) in drawn.iter().enumerate() {
        let Some(at) = control.at.as_ref().filter(|at| sent.brings(at)) else {
            continue;
        };
        if answered.contains(at) {
            continue;
        }
        let filled = passwords.get(at) == Some(&true);
        if let Some(answer) = page.answer(&drawn, control, filled) {
            answered.insert(at);
            answers.push((index, answer));
            let same = drawn[index..].iter().filter(|other| {
                other.at.as_ref() == Some(at) && page.answer(&drawn, other, filled).is_some()
            });
            origin.controls.push(same.map(Drawn::place).collect());
        }
    }
    for told in &sent.texts {
        // The controls the text is made of whose own values didn't come.
        let made_of: Vec<(usize, &Drawn, &Pointer)> = drawn
            .iter()
            .enumerate()
            .filter_map(|(index, control)| Some((index, control, control.at.as_ref()?)))
            .filter(|(_, _, at)| told.reads.reach(at) && !sent.brings(at))
            .collect();
        let Some((first, ..)) = made_of.iter().find(|(_, _, at)| !answered.contains(at)) else {
            continue;
        };
        let controls: Vec<(&Drawn, &Pointer)> = made_of
            .iter()
            .map(|(_, control, at)| (*control, *at))
            .collect();
        if let Some(answer) = page.told(&drawn, told, &controls, &sent, &passwords, scope) {
            answers.push((*first, answer));
            answered.extend(controls.iter().map(|(_, at)| *at));
            let made_of = controls.iter().map(|(control, _)| control.place());
            origin.controls.push(made_of.collect());
        }
    }
    answers.sort_by_key(|(index, _)| *index);
    let mut answers: Vec<SurfaceAnswer> = answers.into_iter().map(|(_, answer)| answer).collect();

    let place = drawn
        .iter()
        .position(|drawn| drawn.component.id() == source && drawn.scope == *scope)?;
    origin.button = Some(drawn[place].place());
    if answers.is_empty() || origin.says_more || !origin.rivals.is_empty() {
        answers.insert(0, page.press(&drawn, place, event));
    }
    Some(answers)
}

/// A component where the surface draws it.
struct Drawn<'a> {
    component: &'a Component,
    scope: Scope,
    /// How many components it is inside of. What follows it with a greater
    /// depth is in it.
    depth: usize,
    /// The innermost [`SECTION`] around it, as an index into what is drawn.
    section: Option<usize>,
    /// Where the value this control edits is, if it is one.
    at: Option<Pointer>,
}

impl<'a> Drawn<'a> {
    fn new(component: &'a Component, scope: Scope, depth: usize, section: Option<usize>) -> Self {
        let at = match component.properties().get("value") {
            Some(Property::Value(Expr::Path(path))) => pointer(path, &scope),
            _ => None,
        };
        Self {
            component,
            scope,
            depth,
            section,
            at,
        }
    }

    fn place(&self) -> Place {
        (self.component.id().to_owned(), self.scope.clone())
    }
}

/// A surface with data of its own.
struct Page<'a> {
    components: HashMap<&'a str, &'a Component>,
    data: DataModel,
    functions: Functions,
}

impl<'a> Page<'a> {
    /// What the root reaches, in the order it is drawn; `None` past
    /// [`MAX_RESOLVED`], where a password field could go unseen.
    fn drawn(&self) -> Option<Vec<Drawn<'a>>> {
        let mut drawn = Vec::new();
        let mut pending = vec![("root", Scope::root(), 0, None)];
        while let Some((id, scope, depth, section)) = pending.pop() {
            let Some(component) = self.components.get(id).copied() else {
                continue;
            };
            if drawn.len() == MAX_RESOLVED {
                return None;
            }
            let inside = if component.kind() == SECTION {
                Some(drawn.len())
            } else {
                section
            };
            let children = self.children(component, &scope).into_iter().rev();
            pending.extend(children.map(|(id, scope)| (id, scope, depth + 1, inside)));
            drawn.push(Drawn::new(component, scope, depth, section));
        }
        Some(drawn)
    }

    /// The ids of what `component` holds, each with its scope.
    fn children(&self, component: &'a Component, scope: &Scope) -> Vec<(&'a str, Scope)> {
        let mut found = Vec::new();
        for property in component.properties().values() {
            self.push_children(property, scope, &mut found);
        }
        found
    }

    fn push_children(
        &self,
        property: &'a Property,
        scope: &Scope,
        found: &mut Vec<(&'a str, Scope)>,
    ) {
        match property {
            Property::Child(id) => found.push((id, scope.clone())),
            Property::Children(ChildList::Ids(ids)) => {
                found.extend(ids.iter().map(|id| (id.as_str(), scope.clone())));
            }
            Property::Children(ChildList::Template { path, component_id }) => {
                let list = resolve_path(path, Some(scope.path()));
                let items = Pointer::parse(&list)
                    .ok()
                    .and_then(|list| self.data.get(&list)?.as_array().map(Vec::len))
                    .unwrap_or(0);
                let base = list.trim_end_matches('/');
                // One past the limit is enough to be over it.
                found.extend((0..items.min(MAX_RESOLVED + 1)).map(|index| {
                    let scope = Scope::item(format!("{base}/{index}"), index);
                    (component_id.as_str(), scope)
                }));
            }
            Property::List(items) => {
                for item in items {
                    self.push_children(item, scope, found);
                }
            }
            Property::Object(members) => {
                for member in members.values() {
                    self.push_children(member, scope, found);
                }
            }
            Property::Value(_) | Property::Action(_) => {}
        }
    }

    fn evaluate(&self, expr: &Expr, scope: &Scope) -> Value {
        evaluate(&self.data, &self.functions, expr, scope)
    }

    fn value(&self, drawn: &Drawn, property: &str) -> Value {
        match drawn.component.properties().get(property) {
            Some(Property::Value(expr)) => self.evaluate(expr, &drawn.scope),
            _ => Value::Null,
        }
    }

    fn text(&self, drawn: &Drawn, property: &str) -> String {
        text(self.value(drawn, property))
    }

    /// Whether `event`, sent from `scope`, would carry `context`, but for
    /// what the user entered.
    fn sent(&self, event: &Event, context: &Value, scope: &Scope, drawn: &[Drawn]) -> bool {
        let Expr::Object(fields) = &event.context else {
            return true;
        };
        fields.iter().all(|(key, expr)| {
            let entered = || {
                let reads = Reads::of(expr, scope);
                let mut controls = drawn.iter().filter_map(|control| control.at.as_ref());
                controls.any(|at| reads.reach(at))
            };
            context.get(key) == Some(&self.evaluate(expr, scope)) || entered()
        })
    }

    /// Every component as if it stood outside a list, as one that the root no
    /// longer reaches did.
    fn unreached(&self) -> Vec<Drawn<'a>> {
        let components = self.components.values();
        components
            .map(|component| Drawn::new(component, Scope::root(), 0, None))
            .collect()
    }

    /// Writes what the event brought over the data.
    fn enter(&mut self, drawn: &[Drawn], sent: &Sent) {
        // One choice of a picker's says nothing of the others, which the
        // user may have taken back.
        let pickers = drawn
            .iter()
            .filter(|d| d.component.kind() == "ChoicePicker");
        for at in pickers.filter_map(|picker| picker.at.as_ref()) {
            if sent.values.iter().any(|(path, _)| is_above(at, path)) {
                self.clear(at);
            }
        }
        for (at, value) in &sent.values {
            // One that runs through a plain value has no place to show.
            let _ = self.data.set(at, value.clone());
        }
    }

    fn clear(&mut self, at: &Pointer) {
        // Null removes, which can't fail.
        let _ = self.data.set(at, Value::Null);
    }

    /// Takes what the surface's password fields hold out of its data, and
    /// says where they are and whether each held something. A field that the
    /// root doesn't reach counts too: what the user typed in it is still in
    /// their data.
    fn take_passwords(&mut self, drawn: &[Drawn]) -> HashMap<Pointer, bool> {
        let unreached = self.unreached();
        let passwords: HashMap<Pointer, bool> = unreached
            .iter()
            .chain(drawn)
            .filter(|field| self.is_password(field))
            .filter_map(|field| field.at.clone())
            .map(|at| {
                let held = self.data.get(&at).cloned().unwrap_or(Value::Null);
                (at, !text(held).is_empty())
            })
            .collect();
        for at in passwords.keys() {
            // A plain value where the password's object should be may be that
            // object as text.
            let mut above = at.parent();
            while let Some(outer) = above {
                let held = self.data.get(&outer);
                if held.is_some_and(|held| !held.is_object() && !held.is_array()) {
                    self.clear(&outer);
                }
                above = outer.parent();
            }
            self.clear(at);
        }
        passwords
    }

    fn is_password(&self, field: &Drawn) -> bool {
        field.component.kind() == "TextField" && self.text(field, "variant") == "obscured"
    }

    /// What `control` answers, unless it has no value: a cleared field or
    /// choice, or an unticked box. `filled` says whether a password field
    /// held something.
    fn answer(&self, drawn: &[Drawn], control: &Drawn, filled: bool) -> Option<SurfaceAnswer> {
        let section = self.section(drawn, control);
        let label = line(&self.text(control, "label"));
        let value = self.value(control, "value");
        let (question, reply) = match control.component.kind() {
            "TextField" if self.is_password(control) => {
                let label = label.unwrap_or_else(|| "password".to_owned());
                (section, filled.then(|| format!("{label} filled in"))?)
            }
            "CheckBox" => {
                let ticked = value == Value::Bool(true);
                let label = label.unwrap_or_else(|| "ticked".to_owned());
                (section, ticked.then_some(label)?)
            }
            "ChoicePicker" => labelled(section, label, self.chosen(control, &value)?),
            "TextField" | "DateTimeInput" | "Slider" => {
                let entered = match value {
                    Value::Null | Value::Object(_) => return None,
                    value => lines(&text(value))?,
                };
                labelled(section, label, entered)
            }
            _ => return None,
        };
        Some(SurfaceAnswer { question, reply })
    }

    /// The answer a text gives for `controls`, those it is made of whose own
    /// values the event didn't bring: the text. None when it is what it would
    /// be with nothing entered. One made of a password is never shown: it
    /// says that the password was filled in, if nothing else could have
    /// changed it.
    fn told(
        &self,
        drawn: &[Drawn],
        told: &Told,
        controls: &[(&Drawn, &Pointer)],
        sent: &Sent,
        passwords: &HashMap<Pointer, bool>,
        scope: &Scope,
    ) -> Option<SurfaceAnswer> {
        let mut blank = self.data.clone();
        for (_, at) in controls {
            // Null removes, which can't fail.
            let _ = blank.set(at, Value::Null);
        }
        if text(evaluate(&blank, &self.functions, told.call, scope)) == told.text {
            return None;
        }
        let secrets: Vec<&Pointer> = passwords
            .keys()
            .filter(|at| told.reads.unknown || told.reads.reach(at))
            .collect();
        let alone = match controls {
            [(control, _)] => Some(*control),
            _ => None,
        };
        if !secrets.is_empty() {
            let password = alone.filter(|control| self.is_password(control))?;
            let only = !told.reads.unknown && !secrets.iter().any(|at| sent.brings(at));
            return only.then(|| self.answer(drawn, password, /*filled*/ true))?;
        }
        let entered = lines(&told.text)?;
        let (question, reply) = match alone {
            Some(control) => labelled(
                self.section(drawn, control),
                line(&self.text(control, "label")),
                entered,
            ),
            None => (None, entered),
        };
        Some(SurfaceAnswer { question, reply })
    }

    /// The labels of the options of `picker` that `value` holds.
    fn chosen(&self, picker: &Drawn, value: &Value) -> Option<String> {
        let holds = |option: &Value| match value {
            Value::Array(values) => values.contains(option),
            value => value == option,
        };
        let options = self.value(picker, "options");
        let labels: Vec<String> = options
            .as_array()?
            .iter()
            .filter(|option| option.get("value").is_some_and(holds))
            .filter_map(|option| line(&text(option.get("label")?.clone())))
            .collect();
        (!labels.is_empty()).then(|| labels.join(", "))
    }

    /// The title of the section around `inside`.
    fn section(&self, drawn: &[Drawn], inside: &Drawn) -> Option<String> {
        plain_line(&self.text(drawn.get(inside.section?)?, "title"))
    }

    /// Pressing the button at `place` among `drawn` as an answer: its words,
    /// else its event's name.
    fn press(&self, drawn: &[Drawn], place: usize, event: &Event) -> SurfaceAnswer {
        let button = &drawn[place];
        let named = || {
            let label = button.component.accessibility()?.label.as_ref()?;
            line(&text(self.evaluate(label, &button.scope)))
        };
        SurfaceAnswer {
            question: self.section(drawn, button),
            reply: self
                .words(&drawn[place..])
                .or_else(named)
                .or_else(|| line(&event.name))
                .unwrap_or_else(|| "answered".to_owned()),
        }
    }

    /// The answer of a button that stands in several items of a list, any
    /// of which it could have been pressed in, if it is the same in all.
    fn same_press(
        mut self,
        drawn: &[Drawn],
        places: &[usize],
        event: &Event,
    ) -> Option<Vec<SurfaceAnswer>> {
        self.take_passwords(drawn);
        let mut presses = places.iter().map(|place| self.press(drawn, *place, event));
        let first = presses.next()?;
        presses.all(|press| press == first).then(|| vec![first])
    }

    /// The text the first of `drawn` draws, with what is in it.
    fn words(&self, drawn: &[Drawn]) -> Option<String> {
        let (button, after) = drawn.split_first()?;
        let inside = after.iter().take_while(|part| part.depth > button.depth);
        let words: Vec<String> = inside
            .filter(|part| part.component.kind() == "Text")
            .filter_map(|part| plain_line(&self.text(part, "text")))
            .collect();
        line(&words.join(" "))
    }
}

/// The event `component` sends.
fn event(component: &Component) -> Option<&Event> {
    component
        .properties()
        .values()
        .find_map(|property| match property {
            Property::Action(Action::Event(event)) => Some(event),
            _ => None,
        })
}

fn evaluate(data: &DataModel, functions: &Functions, expr: &Expr, scope: &Scope) -> Value {
    let mut context = DataContext::new(data, functions).with_scope(scope.path());
    if let Some(index) = scope.index() {
        context = context.with_index(index);
    }
    context.evaluate(expr).unwrap_or(Value::Null)
}

/// A control's value under its section's title, told apart by its own label
/// from others there, or under its label alone.
fn labelled(
    section: Option<String>,
    label: Option<String>,
    entered: String,
) -> (Option<String>, String) {
    match (section, label) {
        (Some(section), Some(label)) => (Some(section), format!("{label}: {entered}")),
        (section, label) => (section.or(label), entered),
    }
}

/// The buttons that send another event that reads a place `event` reads too,
/// as Approve and Reject beside one note do. `own` is what `event` reads,
/// from each scope it may have been sent from.
fn rivals<'d, 'a>(
    drawn: &'d [Drawn<'a>],
    event: &'d Event,
    own: &'d [Reads],
) -> impl Iterator<Item = &'d Drawn<'a>> {
    drawn.iter().filter(move |other| {
        let sent = self::event(other.component).filter(|sent| *sent != event);
        sent.is_some_and(|sent| {
            let reads = Reads::of_event(sent, &other.scope);
            own.iter().any(|own| own.share(&reads))
        })
    })
}

/// `text` on one line, if it has any.
fn line(text: &str) -> Option<String> {
    let words: Vec<&str> = text
        .split(|ch: char| ch.is_whitespace() || ch.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// `text`, which the user typed, with its lines but without its control
/// characters, if any is left.
fn lines(text: &str) -> Option<String> {
    let kept = text
        .lines()
        .map(|line| line.replace(char::is_control, " ").trim_end().to_owned())
        .collect::<Vec<_>>()
        .join("\n");
    let kept = kept.trim();
    (!kept.is_empty()).then(|| kept.to_owned())
}

#[cfg(test)]
#[path = "answers_tests.rs"]
mod tests;
