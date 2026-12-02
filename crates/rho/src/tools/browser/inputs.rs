//! Each browser tool's input, parsed and checked before the browser starts,
//! so a bad call costs nothing.

use super::actions::{Pointer, Target};
use super::keys::{self, Chord};
use super::schema::{Action, DEFAULT_NOTCHES, KEY_REPEAT, SCROLL_NOTCHES, WAIT_SECONDS};
use super::snapshot::Filter;
use super::tabs::VIEWPORT;
use super::text::{self, Destination};
use rho_browser::cdp::input::{Modifiers, MouseButton};
use rho_sdk::tool::{ToolError, ToolErrorKind};
use serde::Deserialize;
use serde_json::Value;

/// A browser tool call's input.
pub(super) enum Request {
    /// `wait`, which needs no browser.
    Wait { seconds: f64 },
    /// Every other tool, which runs on the session's tabs.
    Tabs(TabsRequest),
}

pub(super) enum TabsRequest {
    Navigate {
        destination: Destination,
        tab_id: Option<String>,
    },
    ReadPage {
        filter: Filter,
        depth: usize,
        element: Option<String>,
        tab_id: Option<String>,
    },
    Find {
        query: String,
        tab_id: Option<String>,
    },
    GetPageText {
        tab_id: Option<String>,
    },
    Screenshot {
        tab_id: Option<String>,
    },
    Zoom {
        region: Region,
        tab_id: Option<String>,
    },
    Scroll {
        x: u32,
        y: u32,
        direction: Direction,
        notches: u8,
        tab_id: Option<String>,
    },
    ScrollTo {
        element: String,
        tab_id: Option<String>,
    },
    Point {
        pointer: Pointer,
        target: Target,
        modifiers: Modifiers,
        tab_id: Option<String>,
    },
    Type {
        text: String,
        tab_id: Option<String>,
    },
    Key {
        /// As the model wrote it, for the reply.
        text: String,
        chords: Vec<Chord>,
        repeat: u8,
        tab_id: Option<String>,
    },
    FormInput {
        element: String,
        value: Value,
        tab_id: Option<String>,
    },
    NewTab,
    ListTabs,
    SwitchTab {
        tab_id: String,
    },
    CloseTab {
        tab_id: String,
    },
}

/// A rectangle within the viewport, in viewport pixels.
#[derive(Debug, Clone, Copy)]
pub(super) struct Region {
    pub(super) x0: u32,
    pub(super) y0: u32,
    pub(super) x1: u32,
    pub(super) y1: u32,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// `read_page`'s `filter` as the model writes it; omitted reads the
/// viewport.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum ReadFilter {
    Interactive,
    All,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum CoordinateTarget {
    Coordinate { x: i64, y: i64 },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum AnyTarget {
    Coordinate {
        x: i64,
        y: i64,
    },
    Ref {
        #[serde(rename = "ref")]
        element: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
enum RefTarget {
    Ref {
        #[serde(rename = "ref")]
        element: String,
    },
}

impl Request {
    pub(super) fn parse(action: Action, arguments: Value) -> Result<Self, ToolError> {
        let tabs = match action {
            Action::Wait => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    duration: f64,
                    #[allow(dead_code)]
                    tab_id: Option<String>,
                }
                let input: Input = parse(arguments)?;
                if !(0.0..=WAIT_SECONDS).contains(&input.duration) {
                    return Err(invalid(format!(
                        "duration must be 0 to {WAIT_SECONDS} seconds; got {}",
                        input.duration
                    )));
                }
                return Ok(Self::Wait {
                    seconds: input.duration,
                });
            }
            Action::Navigate => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    url: String,
                    tab_id: Option<String>,
                }
                let input: Input = parse(arguments)?;
                TabsRequest::Navigate {
                    destination: text::destination(&input.url).map_err(invalid)?,
                    tab_id: input.tab_id,
                }
            }
            Action::ReadPage => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    filter: Option<ReadFilter>,
                    depth: Option<usize>,
                    #[serde(rename = "ref")]
                    element: Option<String>,
                    tab_id: Option<String>,
                }
                let input: Input = parse(arguments)?;
                TabsRequest::ReadPage {
                    filter: match input.filter {
                        None => Filter::Visible,
                        Some(ReadFilter::Interactive) => Filter::Interactive,
                        Some(ReadFilter::All) => Filter::All,
                    },
                    depth: input.depth.unwrap_or(super::schema::DEFAULT_DEPTH).max(1),
                    element: input.element,
                    tab_id: input.tab_id,
                }
            }
            Action::Find => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    query: String,
                    tab_id: Option<String>,
                }
                let input: Input = parse(arguments)?;
                TabsRequest::Find {
                    query: input.query,
                    tab_id: input.tab_id,
                }
            }
            Action::GetPageText => TabsRequest::GetPageText {
                tab_id: parse::<TabOnly>(arguments)?.tab_id,
            },
            Action::Screenshot => TabsRequest::Screenshot {
                tab_id: parse::<TabOnly>(arguments)?.tab_id,
            },
            Action::Zoom => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    region: [i64; 4],
                    tab_id: Option<String>,
                }
                let input: Input = parse(arguments)?;
                TabsRequest::Zoom {
                    region: region(input.region)?,
                    tab_id: input.tab_id,
                }
            }
            Action::Scroll => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    target: CoordinateTarget,
                    scroll_direction: Direction,
                    scroll_amount: Option<u8>,
                    tab_id: Option<String>,
                }
                let input: Input = parse(arguments)?;
                let CoordinateTarget::Coordinate { x, y } = input.target;
                let notches = input.scroll_amount.unwrap_or(DEFAULT_NOTCHES);
                if !SCROLL_NOTCHES.contains(&notches) {
                    return Err(invalid(format!(
                        "scroll_amount must be {} to {}; got {notches}",
                        SCROLL_NOTCHES.start(),
                        SCROLL_NOTCHES.end()
                    )));
                }
                let (x, y) = point(x, y)?;
                TabsRequest::Scroll {
                    x,
                    y,
                    direction: input.scroll_direction,
                    notches,
                    tab_id: input.tab_id,
                }
            }
            Action::ScrollTo => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    target: RefTarget,
                    tab_id: Option<String>,
                }
                let input: Input = parse(arguments)?;
                let RefTarget::Ref { element } = input.target;
                TabsRequest::ScrollTo {
                    element,
                    tab_id: input.tab_id,
                }
            }
            Action::LeftClick
            | Action::RightClick
            | Action::MiddleClick
            | Action::DoubleClick
            | Action::TripleClick
            | Action::Hover => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    target: AnyTarget,
                    modifiers: Option<String>,
                    tab_id: Option<String>,
                }
                let input: Input = parse(arguments)?;
                let click = |button, count| Pointer::Click { button, count };
                let pointer = match action {
                    Action::RightClick => click(MouseButton::Right, 1),
                    Action::MiddleClick => click(MouseButton::Middle, 1),
                    Action::DoubleClick => click(MouseButton::Left, 2),
                    Action::TripleClick => click(MouseButton::Left, 3),
                    Action::Hover if input.modifiers.is_some() => {
                        return Err(invalid("hover takes no modifiers"));
                    }
                    Action::Hover => Pointer::Hover,
                    _ => click(MouseButton::Left, 1),
                };
                let target = match input.target {
                    AnyTarget::Coordinate { x, y } => {
                        let (x, y) = point(x, y)?;
                        Target::Point { x, y }
                    }
                    AnyTarget::Ref { element } => Target::Ref(element),
                };
                let modifiers = match input.modifiers.as_deref() {
                    None | Some("") => Modifiers::NONE,
                    Some(text) => keys::modifiers(text).map_err(invalid)?,
                };
                TabsRequest::Point {
                    pointer,
                    target,
                    modifiers,
                    tab_id: input.tab_id,
                }
            }
            Action::Type => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    text: String,
                    tab_id: Option<String>,
                }
                let input: Input = parse(arguments)?;
                TabsRequest::Type {
                    text: input.text,
                    tab_id: input.tab_id,
                }
            }
            Action::Key => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    text: String,
                    repeat: Option<u8>,
                    tab_id: Option<String>,
                }
                let input: Input = parse(arguments)?;
                let repeat = input.repeat.unwrap_or(1);
                if !KEY_REPEAT.contains(&repeat) {
                    return Err(invalid(format!(
                        "repeat must be {} to {}; got {repeat}",
                        KEY_REPEAT.start(),
                        KEY_REPEAT.end()
                    )));
                }
                TabsRequest::Key {
                    chords: keys::sequence(&input.text).map_err(invalid)?,
                    text: input.text,
                    repeat,
                    tab_id: input.tab_id,
                }
            }
            Action::FormInput => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    target: RefTarget,
                    value: Value,
                    tab_id: Option<String>,
                }
                let input: Input = parse(arguments)?;
                if !matches!(
                    input.value,
                    Value::String(_) | Value::Number(_) | Value::Bool(_)
                ) {
                    return Err(invalid(format!(
                        "value must be a string, number or boolean; got {}",
                        input.value
                    )));
                }
                let RefTarget::Ref { element } = input.target;
                TabsRequest::FormInput {
                    element,
                    value: input.value,
                    tab_id: input.tab_id,
                }
            }
            Action::NewTab => {
                parse::<NoInput>(arguments)?;
                TabsRequest::NewTab
            }
            Action::ListTabs => {
                parse::<NoInput>(arguments)?;
                TabsRequest::ListTabs
            }
            Action::SwitchTab => TabsRequest::SwitchTab {
                tab_id: parse::<TabInput>(arguments)?.tab_id,
            },
            Action::CloseTab => TabsRequest::CloseTab {
                tab_id: parse::<TabInput>(arguments)?.tab_id,
            },
        };
        Ok(Self::Tabs(tabs))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoInput {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TabOnly {
    tab_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TabInput {
    tab_id: String,
}

fn parse<T: serde::de::DeserializeOwned>(arguments: Value) -> Result<T, ToolError> {
    serde_json::from_value(arguments).map_err(|error| invalid(error.to_string()))
}

fn invalid(message: impl Into<String>) -> ToolError {
    ToolError::new(ToolErrorKind::InvalidArguments, message)
}

/// `[x0, y0, x1, y1]`, if it is a non-empty rectangle within the viewport.
fn region([x0, y0, x1, y1]: [i64; 4]) -> Result<Region, ToolError> {
    let (width, height) = (i64::from(VIEWPORT.width), i64::from(VIEWPORT.height));
    if !(0 <= x0 && x0 < x1 && x1 <= width && 0 <= y0 && y0 < y1 && y1 <= height) {
        return Err(invalid(format!(
            "region must be [x0, y0, x1, y1] with 0 <= x0 < x1 <= {width} and 0 <= y0 < y1 <= {height}; got [{x0}, {y0}, {x1}, {y1}]"
        )));
    }
    let pixels = |value: i64| u32::try_from(value).expect("checked against the viewport");
    Ok(Region {
        x0: pixels(x0),
        y0: pixels(y0),
        x1: pixels(x1),
        y1: pixels(y1),
    })
}

/// `(x, y)`, if it is within the viewport.
fn point(x: i64, y: i64) -> Result<(u32, u32), ToolError> {
    let (width, height) = (i64::from(VIEWPORT.width), i64::from(VIEWPORT.height));
    if (0..width).contains(&x) && (0..height).contains(&y) {
        let pixels = |value: i64| u32::try_from(value).expect("checked against the viewport");
        Ok((pixels(x), pixels(y)))
    } else {
        Err(invalid(format!(
            "({x}, {y}) is outside the {width}x{height} viewport"
        )))
    }
}
