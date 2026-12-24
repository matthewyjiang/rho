//! What a layout says of an `Items` or a `Facts`, read once from its
//! component.

use serde_json::Value;
use thiserror::Error;

use crate::action::Action;
use crate::component::{ChildList, Component, Property};
use crate::expr::Expr;
use crate::pointer::{resolve_path, Pointer};
use crate::resolve::Scope;
use crate::said::{said, ItemPath};
use crate::surface::Surface;

/// What a layout says of an `Items`. Which list it shows, and where in an
/// item each thing it says is.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemsSpec {
    /// The list, in the data model.
    pub list: Pointer,
    pub(super) title: ItemPath,
    pub(super) state: Option<ItemPath>,
    pub(super) agent: Option<ItemPath>,
    pub(super) level: Option<ItemPath>,
    pub(super) age: Option<ItemPath>,
    pub(super) ask: Option<ItemPath>,
    pub(super) line: Vec<Part>,
    /// The component a row opens to.
    pub details: Option<String>,
    /// What an answer to an item's question sends.
    pub answer: Option<Action>,
    /// What opening the agent on an item sends.
    pub open: Option<Action>,
    pub(super) group: Vec<Choice>,
    pub(super) filter: Vec<Choice>,
    pub(super) sort: Vec<Choice>,
    pub(super) search: Vec<ItemPath>,
}

/// One thing to group, filter or order by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Choice {
    pub(super) label: String,
    pub(super) path: ItemPath,
    pub(super) empty: Option<String>,
    pub(super) order: Vec<String>,
    pub(super) descending: bool,
}

/// One value a row or a `Facts` shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Part {
    pub(super) path: ItemPath,
    label: Option<String>,
    unit: String,
}

/// Why a component can't be read as an `Items`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ItemsError {
    /// There is no such component, or it is another one.
    #[error("component '{0}' is not an Items")]
    NotItems(String),
    /// `items` isn't a data binding to a place in the data model.
    #[error("component '{0}': items must be a data binding")]
    NotBound(String),
}

impl ItemsSpec {
    /// Reads the `Items` component `id` of `surface`, in `scope`.
    ///
    /// # Errors
    ///
    /// Fails when `id` is no `Items`, or its `items` is no binding.
    pub fn read(surface: &Surface, id: &str, scope: &Scope) -> Result<Self, ItemsError> {
        let component = surface
            .component(id)
            .filter(|component| component.kind() == "Items")
            .ok_or_else(|| ItemsError::NotItems(id.to_owned()))?;
        let list =
            bound(component, "items", scope).ok_or_else(|| ItemsError::NotBound(id.to_owned()))?;
        let path = |name: &str| {
            literal(component, name)?
                .as_str()
                .filter(|path| !path.is_empty())
                .map(ItemPath::parse)
        };
        Ok(Self {
            list,
            title: path("title").unwrap_or_else(|| ItemPath::parse("title")),
            state: path("state"),
            agent: path("agent"),
            level: path("level"),
            age: path("age"),
            ask: path("ask"),
            line: parts(component, "line"),
            details: child(component, "details"),
            answer: action(component, "answer"),
            open: action(component, "open"),
            group: choices(component, "group"),
            filter: choices(component, "filter"),
            sort: choices(component, "sort"),
            search: list_of(component, "search")
                .filter_map(Value::as_str)
                .map(ItemPath::parse)
                .collect(),
        })
    }

    /// Whether its rows say how old an item is, which changes with time.
    #[must_use]
    pub fn tells_age(&self) -> bool {
        self.age.is_some()
    }
}

impl Choice {
    fn read(choice: &Value) -> Option<Self> {
        let text = |key: &str| choice.get(key).and_then(Value::as_str).map(str::to_owned);
        let order = choice.get("order").and_then(Value::as_array);
        Some(Self {
            label: text("label")?,
            path: ItemPath::parse(&text("path")?),
            empty: text("empty"),
            order: order.into_iter().flatten().map(said).collect(),
            descending: choice.get("descending") == Some(&Value::Bool(true)),
        })
    }
}

impl Part {
    fn read(part: &Value) -> Option<Self> {
        let text = |key: &str| part.get(key).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            path: ItemPath::parse(&text("path")?),
            label: text("label"),
            unit: text("unit").unwrap_or_default(),
        })
    }

    fn value(&self, item: &Value) -> Option<String> {
        Some(format!("{}{}", self.path.text(item)?, self.unit))
    }

    /// Its label and value in a row.
    pub(super) fn words(&self, item: &Value) -> Option<String> {
        let value = self.value(item)?;
        Some(match &self.label {
            Some(label) => format!("{label} {value}"),
            None => value,
        })
    }
}

/// One labelled value of a `Facts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    /// What it is.
    pub label: String,
    /// It, as a person reads it: `Yes` and `No` for true and false.
    pub value: String,
}

impl Fact {
    /// The values the `Facts` component `id` of `surface` shows in `scope`,
    /// without those the data lacks.
    #[must_use]
    pub fn read(surface: &Surface, id: &str, scope: &Scope) -> Vec<Self> {
        let item = Pointer::parse(scope.path())
            .ok()
            .and_then(|path| surface.data().get(&path));
        let (Some(component), Some(item)) = (surface.component(id), item) else {
            return Vec::new();
        };
        parts(component, "facts")
            .into_iter()
            .filter_map(|part| {
                Some(Self {
                    value: part.value(item)?,
                    label: part.label.unwrap_or_default(),
                })
            })
            .collect()
    }
}

/// `action`, a component's, with `value` as `key` of its context: which
/// answer it was. A function call is left as it is.
#[must_use]
pub fn with_context(action: &Action, key: &str, value: &str) -> Action {
    let mut action = action.clone();
    if let Action::Event(event) = &mut action {
        let value = Value::String(value.to_owned());
        match &mut event.context {
            Expr::Literal(Value::Object(members)) => {
                members.insert(key.to_owned(), value);
            }
            Expr::Object(members) => {
                members.insert(key.to_owned(), Expr::Literal(value));
            }
            _ => {}
        }
    }
    action
}

/// Where property `name` of `component` is bound in the data model.
fn bound(component: &Component, name: &str, scope: &Scope) -> Option<Pointer> {
    let Property::Value(Expr::Path(path)) = component.properties().get(name)? else {
        return None;
    };
    Pointer::parse(&resolve_path(path, Some(scope.path()))).ok()
}

fn literal<'c>(component: &'c Component, name: &str) -> Option<&'c Value> {
    match component.properties().get(name)? {
        Property::Value(Expr::Literal(value)) => Some(value),
        _ => None,
    }
}

fn list_of<'c>(component: &'c Component, name: &str) -> impl Iterator<Item = &'c Value> {
    let list = literal(component, name).and_then(Value::as_array);
    list.into_iter().flatten()
}

fn choices(component: &Component, name: &str) -> Vec<Choice> {
    list_of(component, name).filter_map(Choice::read).collect()
}

fn parts(component: &Component, name: &str) -> Vec<Part> {
    list_of(component, name).filter_map(Part::read).collect()
}

fn child(component: &Component, name: &str) -> Option<String> {
    match component.properties().get(name)? {
        Property::Child(id) => Some(id.clone()),
        Property::Children(ChildList::Template { component_id, .. }) => Some(component_id.clone()),
        _ => None,
    }
}

fn action(component: &Component, name: &str) -> Option<Action> {
    match component.properties().get(name)? {
        Property::Action(action) => Some(action.clone()),
        _ => None,
    }
}
