//! One surface read out of the A2UI processor: what to draw, and the
//! controls the keyboard reaches.
//!
//! The processor holds components by catalog name with untyped properties.
//! [`build`] reads them once into [`Node`]s, so drawing and input match on
//! types and never look a property up by name. A component or property
//! this module does not know draws as a placeholder.

use std::collections::{BTreeMap, HashMap, HashSet};

use rho_a2ui::{
    resolve_path, Action, ChildRef, Expr, MessageProcessor, Pointer, Property, Resolved,
    ResolvedComponent, Scope, Severity,
};
use serde_json::Value;

use super::search::{LongList, Search};

/// How many components one surface draws. A template over a long list
/// draws a component per item, and a surface that large is cut off here.
pub(super) const MAX_NODES: usize = 2_000;

/// How deep components nest before the rest is cut off.
const MAX_DEPTH: usize = 64;

/// A surface as it stands.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SurfaceTree {
    pub(super) root: Node,
    /// A button can repeat a field's required check. Show the same failure once, beside the field.
    pub(super) field_checks: HashSet<Failure>,
    /// The controls the keyboard reaches, in the order they are drawn.
    /// A [`Node`] names its control by its index here.
    pub(super) focusables: Vec<Focusable>,
    /// The long lists, which a [`Node::LongList`] names by index.
    pub(super) lists: Vec<LongList>,
}

/// A component instance: one component, in the scope it was resolved in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Target {
    pub(super) component: String,
    pub(super) scope: Scope,
}

/// A control the keyboard reaches.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Focusable {
    pub(super) target: Target,
    pub(super) control: Control,
    /// Whether its value was sent, and takes no change until the lock ends. A
    /// button's own lock is in its [`Button`].
    pub(super) locked: bool,
}

/// What a control does, and what it writes to.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Control {
    Button(Button),
    Collapsible {
        open: bool,
    },
    /// The search of a long list.
    Search,
    /// A row of a long list that has no control of its own: a place to be.
    Row,
    /// Shows or hides a modal's content.
    Modal,
    /// Switches among this many tabs.
    Tabs {
        count: usize,
    },
    CheckBox {
        binding: Pointer,
    },
    Field {
        binding: Pointer,
        kind: FieldKind,
    },
    /// One option of a choice picker, whose selection is a list of values
    /// at `binding`.
    Choice {
        binding: Pointer,
        value: String,
        multiple: bool,
    },
    Slider {
        binding: Pointer,
        min: f64,
        max: f64,
        step: f64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Button {
    Ready { action: Box<Action>, group: Target },
    Invalid,
    Sent,
    Locked,
}

/// What a text field takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FieldKind {
    Short,
    Long,
    Number,
    Obscured,
    /// An ISO 8601 date, time, or both.
    DateTime {
        date: bool,
        time: bool,
    },
}

impl FieldKind {
    /// What a `TextField` of `variant` takes.
    pub(super) fn of_text(variant: Option<&str>) -> Self {
        match variant {
            Some("longText") => Self::Long,
            Some("number") => Self::Number,
            Some("obscured") => Self::Obscured,
            _ => Self::Short,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ButtonVariant {
    Default,
    Primary,
    Borderless,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MediaKind {
    /// With the size to draw the picture at. `None` stays a line: an icon or
    /// an avatar, too small for a terminal to draw, and one among the actions
    /// of a Collapsible, which show while it is closed.
    Image(Option<PictureSize>),
    Video,
    Audio,
}

/// How large the agent wants a picture, by A2UI's `variant`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PictureSize {
    Small,
    Medium,
    Large,
    /// As wide as it can be.
    Header,
}

/// How much a `Text` weighs among the text around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TextRole {
    Heading,
    Body,
    Caption,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Justify {
    Start,
    Center,
    End,
    Between,
    Around,
    Evenly,
    Stretch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Align {
    Start,
    Center,
    End,
    Stretch,
}

/// A check that failed, as the surface shows it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Failure {
    pub(super) required: Option<Pointer>,
    pub(super) message: String,
    pub(super) blocks: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ChoiceOption {
    pub(super) label: String,
    pub(super) selected: bool,
    /// Its control, when the picker's value is bound.
    pub(super) focus: Option<usize>,
}

/// A row gives its remaining width to children with a positive weight.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RowItem {
    pub(super) node: Node,
    pub(super) weight: Option<f64>,
}

/// Something to draw. `focus` is the control's index in
/// [`SurfaceTree::focusables`]; an input whose value is not bound to the
/// data model has none, since nothing would keep what the user entered.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Node {
    Text {
        text: String,
        role: TextRole,
    },
    Icon(String),
    Media {
        kind: MediaKind,
        description: String,
        url: String,
    },
    Divider,
    VerticalRule,
    Row {
        items: Vec<RowItem>,
        justify: Justify,
        align: Align,
    },
    Column {
        children: Vec<Node>,
        align: Align,
    },
    /// A vertical list with a search, by its index in [`SurfaceTree::lists`].
    LongList(usize),
    Card(Box<Node>),
    Tabs {
        focus: usize,
        titles: Vec<String>,
        active: usize,
        body: Option<Box<Node>>,
    },
    Modal {
        focus: usize,
        label: String,
        /// The content, while the modal is open.
        content: Option<Box<Node>>,
    },
    Collapsible {
        focus: usize,
        title: String,
        icon: Option<String>,
        actions: Vec<Node>,
        content: Option<Box<Node>>,
    },
    Button {
        focus: usize,
        label: String,
        variant: ButtonVariant,
        failures: Vec<Failure>,
    },
    CheckBox {
        focus: Option<usize>,
        label: String,
        checked: bool,
        failures: Vec<Failure>,
    },
    Field {
        touched: bool,
        focus: Option<usize>,
        label: String,
        value: String,
        placeholder: String,
        kind: FieldKind,
        failures: Vec<Failure>,
    },
    Choices {
        label: String,
        options: Vec<ChoiceOption>,
        multiple: bool,
        chips: bool,
        failures: Vec<Failure>,
    },
    Slider {
        focus: Option<usize>,
        label: String,
        value: f64,
        min: f64,
        max: f64,
        failures: Vec<Failure>,
    },
    /// A component this client cannot draw, by its catalog name, or the
    /// place where a surface too large to draw was cut off.
    Placeholder(String),
}

impl SurfaceTree {
    /// The address of every `Image` in it that is drawn as a picture.
    pub(super) fn picture_urls(&self) -> Vec<&str> {
        let mut urls = Vec::new();
        self.root.picture_urls(&mut urls);
        for row in self.lists.iter().flat_map(|list| &list.rows) {
            row.node.picture_urls(&mut urls);
        }
        urls
    }
}

impl Node {
    /// Adds the address of every `Image` in it that is drawn as a picture.
    fn picture_urls<'a>(&'a self, urls: &mut Vec<&'a str>) {
        match self {
            Self::Media {
                kind: MediaKind::Image(Some(_)),
                url,
                ..
            } => urls.push(url),
            Self::Row { items, .. } => {
                for item in items {
                    item.node.picture_urls(urls);
                }
            }
            Self::Column { children, .. } => {
                for child in children {
                    child.picture_urls(urls);
                }
            }
            Self::Card(content)
            | Self::Tabs {
                body: Some(content),
                ..
            }
            | Self::Modal {
                content: Some(content),
                ..
            }
            | Self::Collapsible {
                content: Some(content),
                ..
            } => content.picture_urls(urls),
            // Its rows are in the tree's lists, not in it.
            Self::LongList(_)
            | Self::Text { .. }
            | Self::Icon(_)
            | Self::Media { .. }
            | Self::Divider
            | Self::VerticalRule
            | Self::Tabs { body: None, .. }
            | Self::Modal { content: None, .. }
            | Self::Collapsible { content: None, .. }
            | Self::Button { .. }
            | Self::CheckBox { .. }
            | Self::Field { .. }
            | Self::Choices { .. }
            | Self::Slider { .. }
            | Self::Placeholder(_) => {}
        }
    }

    /// The checks of its own that failed.
    pub(super) fn failures(&self) -> &[Failure] {
        match self {
            Self::Button { failures, .. }
            | Self::CheckBox { failures, .. }
            | Self::Field { failures, .. }
            | Self::Choices { failures, .. }
            | Self::Slider { failures, .. } => failures,
            Self::Text { .. }
            | Self::Icon(_)
            | Self::Media { .. }
            | Self::Divider
            | Self::VerticalRule
            | Self::Row { .. }
            | Self::Column { .. }
            | Self::LongList(_)
            | Self::Card(_)
            | Self::Tabs { .. }
            | Self::Modal { .. }
            | Self::Collapsible { .. }
            | Self::Placeholder(_) => &[],
        }
    }
}

/// Reader choices that the surface's data model does not hold.
#[derive(Default)]
pub(super) struct LocalState {
    pub(super) selections: HashMap<Target, usize>,
    pub(super) sections: HashMap<Target, bool>,
    /// By the list each is of.
    pub(super) searches: HashMap<Target, Search>,
    /// The button whose answer the session accepted, by group.
    pub(super) answers: HashMap<Target, Target>,
    /// The controls beside a title whose value an accepted event brought to
    /// the session, with the Collapsible each stands beside.
    pub(super) carried: HashMap<Target, Target>,
    /// The fields the user edited or left, with the data each was bound to:
    /// a field bound elsewhere starts untouched.
    pub(super) touched: HashMap<Target, Pointer>,
}

/// Reads `surface` out of `processor`, or `None` when it has no such
/// surface or the surface has no `root` yet.
pub(super) fn build(
    processor: &MessageProcessor,
    surface: &str,
    local: &LocalState,
) -> Option<SurfaceTree> {
    let mut builder = Builder {
        processor,
        surface,
        local,
        section: None,
        parent: None,
        field_checks: HashSet::new(),
        focusables: Vec::new(),
        among_actions: false,
        lists: Vec::new(),
        in_long_list: false,
        nodes: 0,
    };
    let root = ChildRef {
        id: "root".to_owned(),
        scope: Scope::root(),
    };
    processor.resolve(surface, &root.id, &root.scope)?;
    let root = builder.node(&root, 0);
    Some(SurfaceTree {
        root,
        field_checks: builder.field_checks,
        focusables: builder.focusables,
        lists: builder.lists,
    })
}

/// Where in the data model `property` of `target` is bound, for a two-way
/// binding to write what the user enters. A literal or a computed value has
/// no such place.
pub(super) fn binding(
    processor: &MessageProcessor,
    surface: &str,
    target: &Target,
    property: &str,
) -> Option<Pointer> {
    let component = processor.surface(surface)?.component(&target.component)?;
    let Property::Value(Expr::Path(path)) = component.properties().get(property)? else {
        return None;
    };
    Pointer::parse(&resolve_path(path, Some(target.scope.path()))).ok()
}

pub(super) struct Builder<'a> {
    pub(super) processor: &'a MessageProcessor,
    pub(super) surface: &'a str,
    pub(super) local: &'a LocalState,
    section: Option<Target>,
    parent: Option<Target>,
    field_checks: HashSet<Failure>,
    pub(super) focusables: Vec<Focusable>,
    /// Whether it reads the actions of a Collapsible.
    among_actions: bool,
    pub(super) lists: Vec<LongList>,
    /// A list in a row of a long one is part of that row, without a search.
    pub(super) in_long_list: bool,
    pub(super) nodes: usize,
}

/// A resolved component's properties, read by name.
pub(super) struct Properties<'a>(pub(super) &'a BTreeMap<String, Resolved>);

impl<'a> Properties<'a> {
    pub(super) fn text(&self, name: &str) -> String {
        self.0
            .get(name)
            .and_then(Resolved::text)
            .unwrap_or_default()
    }

    fn literal(&self, name: &str) -> Option<&'a str> {
        self.0.get(name)?.value()?.as_str()
    }

    fn number(&self, name: &str) -> Option<f64> {
        self.0.get(name).and_then(Resolved::number)
    }

    fn flag(&self, name: &str) -> bool {
        self.0
            .get(name)
            .and_then(Resolved::boolean)
            .unwrap_or(false)
    }

    pub(super) fn child(&self, name: &str) -> Option<&'a ChildRef> {
        match self.0.get(name)? {
            Resolved::Child(child) => Some(child),
            _ => None,
        }
    }

    fn children(&self, name: &str) -> &'a [ChildRef] {
        match self.0.get(name) {
            Some(Resolved::Children(children)) => children,
            _ => &[],
        }
    }
}

impl Builder<'_> {
    pub(super) fn node(&mut self, child: &ChildRef, depth: usize) -> Node {
        self.item(child, depth).node
    }

    fn item(&mut self, child: &ChildRef, depth: usize) -> RowItem {
        if self.nodes == MAX_NODES || depth == MAX_DEPTH {
            return RowItem {
                node: Node::Placeholder("more".to_owned()),
                weight: None,
            };
        }
        self.nodes += 1;
        let Some(resolved) = self
            .processor
            .resolve(self.surface, &child.id, &child.scope)
        else {
            return RowItem {
                node: Node::Placeholder(child.id.clone()),
                weight: None,
            };
        };
        let target = Target {
            component: child.id.clone(),
            scope: child.scope.clone(),
        };
        let properties = Properties(&resolved.properties);
        let failures = self.failures(&target, &resolved);
        let parent = self.parent.replace(target.clone());
        let node = match resolved.kind.as_str() {
            "Text" => Node::Text {
                text: properties.text("text"),
                role: match properties.literal("variant") {
                    Some("h1" | "h2" | "h3" | "h4" | "h5") => TextRole::Heading,
                    Some("caption") => TextRole::Caption,
                    _ => TextRole::Body,
                },
            },
            "Icon" => Node::Icon(properties.literal("name").unwrap_or_default().to_owned()),
            "Image" => {
                let size = match properties.literal("variant") {
                    _ if self.among_actions => None,
                    Some("icon" | "avatar") => None,
                    Some("smallFeature") => Some(PictureSize::Small),
                    Some("largeFeature") => Some(PictureSize::Large),
                    Some("header") => Some(PictureSize::Header),
                    _ => Some(PictureSize::Medium),
                };
                media(MediaKind::Image(size), &properties)
            }
            "Video" => media(MediaKind::Video, &properties),
            "AudioPlayer" => media(MediaKind::Audio, &properties),
            "Divider" if properties.literal("axis") == Some("vertical") => Node::VerticalRule,
            "Divider" => Node::Divider,
            "Row" | "Column" | "List" => {
                let children = properties.children("children");
                let justify = match properties.literal("justify") {
                    Some("center") => Justify::Center,
                    Some("end") => Justify::End,
                    Some("spaceAround") => Justify::Around,
                    Some("spaceBetween") => Justify::Between,
                    Some("spaceEvenly") => Justify::Evenly,
                    Some("stretch") => Justify::Stretch,
                    _ => Justify::Start,
                };
                let align = match properties.literal("align") {
                    Some("center") => Align::Center,
                    Some("end") => Align::End,
                    Some("start") => Align::Start,
                    _ => Align::Stretch,
                };
                if resolved.kind == "Row" || properties.literal("direction") == Some("horizontal") {
                    let items = children
                        .iter()
                        .map(|child| self.item(child, depth + 1))
                        .collect();
                    Node::Row {
                        items,
                        justify,
                        align,
                    }
                } else {
                    let long = (resolved.kind == "List")
                        .then(|| self.long_list(&target, children, align, depth))
                        .flatten();
                    long.unwrap_or_else(|| Node::Column {
                        children: self.nodes_of(children, depth),
                        align,
                    })
                }
            }
            "Card" => match properties.child("child") {
                Some(child) => Node::Card(Box::new(self.node(child, depth + 1))),
                None => Node::Placeholder(resolved.kind),
            },
            "Tabs" => self.tabs(target, &resolved, depth),
            "Modal" => {
                let label = properties
                    .child("trigger")
                    .map(|trigger| self.label(trigger, depth + 1))
                    .unwrap_or_default();
                let open = self
                    .local
                    .selections
                    .get(&target)
                    .is_some_and(|open| *open != 0);
                let focus = self.focusable(target, Control::Modal);
                let content = properties
                    .child("content")
                    .filter(|_| open)
                    .map(|content| Box::new(self.node(content, depth + 1)));
                Node::Modal {
                    focus,
                    label,
                    content,
                }
            }
            "Collapsible" => {
                let section = self.section.replace(target.clone());
                let open = self
                    .local
                    .sections
                    .get(&target)
                    .copied()
                    .unwrap_or_else(|| properties.flag("open"));
                let focus = self.focusable(target, Control::Collapsible { open });
                let outside = std::mem::replace(&mut self.among_actions, true);
                let actions = self.nodes_of(properties.children("actions"), depth);
                self.among_actions = outside;
                let content = properties
                    .child("content")
                    .filter(|_| open)
                    .map(|child| Box::new(self.node(child, depth + 1)));
                self.section = section;
                Node::Collapsible {
                    focus,
                    title: properties.text("title"),
                    icon: properties.literal("icon").map(str::to_owned),
                    actions,
                    content,
                }
            }
            "Button" => {
                let label = properties
                    .child("child")
                    .map(|child| self.label(child, depth + 1))
                    .unwrap_or_default();
                let group = self.section.as_ref().or(parent.as_ref()).unwrap_or(&target);
                let button = match self.local.answers.get(group) {
                    Some(sent) if sent == &target => Button::Sent,
                    Some(_) => Button::Locked,
                    None => match resolved.properties.get("action") {
                        Some(Resolved::Action(action)) if !blocked(&failures) => Button::Ready {
                            action: Box::new(action.clone()),
                            group: group.clone(),
                        },
                        _ => Button::Invalid,
                    },
                };
                Node::Button {
                    focus: self.focusable(target, Control::Button(button)),
                    label,
                    variant: match properties.literal("variant") {
                        Some("primary") => ButtonVariant::Primary,
                        Some("borderless") => ButtonVariant::Borderless,
                        _ => ButtonVariant::Default,
                    },
                    failures,
                }
            }
            "CheckBox" => Node::CheckBox {
                focus: self
                    .binding(&target, "value")
                    .map(|binding| self.focusable(target, Control::CheckBox { binding })),
                label: properties.text("label"),
                checked: properties.flag("value"),
                failures,
            },
            "TextField" => {
                let kind = FieldKind::of_text(properties.literal("variant"));
                self.field(target, &properties, kind, failures)
            }
            "DateTimeInput" => {
                let kind = FieldKind::DateTime {
                    date: properties.flag("enableDate"),
                    time: properties.flag("enableTime"),
                };
                self.field(target, &properties, kind, failures)
            }
            "ChoicePicker" => self.choices(target, &properties, failures),
            "Slider" => {
                let min = properties.number("min").unwrap_or(0.0);
                let max = properties.number("max").unwrap_or(min).max(min);
                let step = match properties.number("steps") {
                    Some(steps) if steps >= 1.0 => (max - min) / steps,
                    _ if max - min > 20.0 => (max - min) / 20.0,
                    _ => 1.0,
                };
                Node::Slider {
                    focus: self.binding(&target, "value").map(|binding| {
                        self.focusable(
                            target,
                            Control::Slider {
                                binding,
                                min,
                                max,
                                step,
                            },
                        )
                    }),
                    label: properties.text("label"),
                    value: properties.number("value").unwrap_or(min).clamp(min, max),
                    min,
                    max,
                    failures,
                }
            }
            _ => Node::Placeholder(resolved.kind),
        };
        self.parent = parent;
        RowItem {
            node,
            weight: properties.number("weight").filter(|w| *w > 0.0),
        }
    }

    fn nodes_of(&mut self, children: &[ChildRef], depth: usize) -> Vec<Node> {
        children
            .iter()
            .map(|child| self.node(child, depth + 1))
            .collect()
    }

    fn tabs(&mut self, target: Target, resolved: &ResolvedComponent, depth: usize) -> Node {
        let tabs: Vec<(String, Option<&ChildRef>)> = match resolved.properties.get("tabs") {
            Some(Resolved::List(tabs)) => tabs
                .iter()
                .filter_map(|tab| match tab {
                    Resolved::Object(tab) => {
                        let tab = Properties(tab);
                        Some((tab.text("title"), tab.child("child")))
                    }
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let active = self
            .local
            .selections
            .get(&target)
            .copied()
            .unwrap_or(0)
            .min(tabs.len().saturating_sub(1));
        let focus = self.focusable(target, Control::Tabs { count: tabs.len() });
        let body = tabs
            .get(active)
            .and_then(|(_, child)| *child)
            .map(|child| Box::new(self.node(child, depth + 1)));
        Node::Tabs {
            focus,
            titles: tabs.into_iter().map(|(title, _)| title).collect(),
            active,
            body,
        }
    }

    fn field(
        &mut self,
        target: Target,
        properties: &Properties<'_>,
        kind: FieldKind,
        failures: Vec<Failure>,
    ) -> Node {
        let binding = self.binding(&target, "value");
        let touched = binding.is_some() && self.local.touched.get(&target) == binding.as_ref();
        let mut failures = failures;
        for failure in &mut failures {
            if failure.required != binding {
                failure.required = None;
            }
        }
        self.field_checks
            .extend(failures.iter().filter(|f| f.required.is_some()).cloned());
        Node::Field {
            touched,
            focus: binding.map(|binding| self.focusable(target, Control::Field { binding, kind })),
            label: properties.text("label"),
            value: properties.text("value"),
            placeholder: properties.text("placeholder"),
            kind,
            failures,
        }
    }

    fn choices(
        &mut self,
        target: Target,
        properties: &Properties<'_>,
        failures: Vec<Failure>,
    ) -> Node {
        let multiple = properties.literal("variant") == Some("multipleSelection");
        let selected: Vec<&str> = properties
            .0
            .get("value")
            .and_then(Resolved::value)
            .and_then(Value::as_array)
            .map(|values| values.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let binding = self.binding(&target, "value");
        let options = properties
            .0
            .get("options")
            .and_then(Resolved::value)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(|option| {
                let value = option.get("value")?.as_str()?;
                let label = match option.get("label") {
                    Some(Value::String(label)) => label.clone(),
                    _ => value.to_owned(),
                };
                Some(ChoiceOption {
                    label,
                    selected: selected.contains(&value),
                    focus: binding.clone().map(|binding| {
                        self.focusable(
                            target.clone(),
                            Control::Choice {
                                binding,
                                value: value.to_owned(),
                                multiple,
                            },
                        )
                    }),
                })
            })
            .collect();
        Node::Choices {
            label: properties.text("label"),
            options,
            multiple,
            chips: properties.literal("displayStyle") == Some("chips"),
            failures,
        }
    }

    pub(super) fn focusable(&mut self, target: Target, control: Control) -> usize {
        self.focusables.push(Focusable {
            locked: self.local.carried.contains_key(&target),
            target,
            control,
        });
        self.focusables.len() - 1
    }

    fn binding(&self, target: &Target, property: &str) -> Option<Pointer> {
        binding(self.processor, self.surface, target, property)
    }

    /// The text of the component at `child` and of everything under it, on
    /// one line: what a button says.
    fn label(&mut self, child: &ChildRef, depth: usize) -> String {
        let mut parts = Vec::new();
        self.label_parts(child, depth, &mut parts);
        parts.join(" ")
    }

    fn label_parts(&mut self, child: &ChildRef, depth: usize, parts: &mut Vec<String>) {
        if self.nodes == MAX_NODES || depth == MAX_DEPTH {
            return;
        }
        self.nodes += 1;
        let Some(resolved) = self
            .processor
            .resolve(self.surface, &child.id, &child.scope)
        else {
            return;
        };
        let properties = Properties(&resolved.properties);
        match resolved.kind.as_str() {
            "Text" => parts.push(properties.text("text")),
            "Icon" => parts.extend(
                properties
                    .literal("name")
                    .map(|name| super::render::icon_glyph(name).to_owned()),
            ),
            _ => {
                for property in resolved.properties.values() {
                    match property {
                        Resolved::Child(child) => self.label_parts(child, depth + 1, parts),
                        Resolved::Children(children) => {
                            for child in children {
                                self.label_parts(child, depth + 1, parts);
                            }
                        }
                        Resolved::Value(_)
                        | Resolved::Action(_)
                        | Resolved::List(_)
                        | Resolved::Object(_) => {}
                    }
                }
            }
        }
    }
}

fn media(kind: MediaKind, properties: &Properties<'_>) -> Node {
    Node::Media {
        kind,
        description: properties.text("description"),
        url: properties.text("url"),
    }
}

impl Builder<'_> {
    fn failures(&self, target: &Target, resolved: &ResolvedComponent) -> Vec<Failure> {
        let Some(checks) = &resolved.checks else {
            return Vec::new();
        };
        let failures = checks.failures();
        if failures.is_empty() {
            return Vec::new();
        }
        let rules = self
            .processor
            .surface(self.surface)
            .and_then(|surface| surface.component(&target.component))
            .map(|component| component.checks())
            .unwrap_or_default();
        // A failure doesn't name its rule, but failures come in rule order, so
        // the rules that don't pass line up with them. Should the two ever
        // disagree, no message counts as a required field's.
        let mut required: Vec<_> = rules
            .iter()
            .filter(|rule| !self.passes(&rule.condition, target))
            .map(|rule| required_binding(&rule.condition, target))
            .collect();
        if required.len() != failures.len() {
            required = vec![None; failures.len()];
        }
        failures
            .iter()
            .zip(required)
            .map(|(failure, required)| Failure {
                required,
                message: failure
                    .message
                    .clone()
                    .or_else(|| failure.code.clone())
                    .unwrap_or_else(|| "invalid".to_owned()),
                blocks: failure.severity == Severity::Error,
            })
            .collect()
    }

    /// Whether a check on `condition` passes, read as the processor reads it.
    fn passes(&self, condition: &Expr, target: &Target) -> bool {
        self.processor
            .evaluate(self.surface, condition, &target.scope)
            .and_then(Result::ok)
            .and_then(|value| Resolved::Value(value).boolean())
            .unwrap_or(false)
    }
}

fn required_binding(condition: &Expr, target: &Target) -> Option<Pointer> {
    let Expr::Call(call) = condition else {
        return None;
    };
    if call.name != "required" {
        return None;
    }
    let Expr::Path(path) = call.args.get("value")? else {
        return None;
    };
    Pointer::parse(&resolve_path(path, Some(target.scope.path()))).ok()
}

fn blocked(failures: &[Failure]) -> bool {
    failures.iter().any(|failure| failure.blocks)
}

#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;
