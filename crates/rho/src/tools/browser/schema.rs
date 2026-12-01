//! Each browser tool's name, description and input schema, after the
//! members of Anthropic's `browser_toolset_20260801` that read pages and
//! manage tabs, which current models are trained on.

use super::tabs::VIEWPORT;
use super::text::READ_LIMIT;
use serde_json::{json, Value};
use std::ops::RangeInclusive;
use std::time::Duration;

/// How long `navigate` waits for a page. Pages here were ready in 56 ms to
/// 1 s (Wikipedia, GitHub, Hacker News; chrome-headless-shell 158, Linux),
/// and 30 s is also the longest `wait` Anthropic's toolset offers.
pub(super) const NAVIGATION_LIMIT: Duration = Duration::from_secs(30);

/// The longest `wait`, in seconds, as Anthropic's toolset states.
pub(super) const WAIT_SECONDS: f64 = 30.0;

/// How far one notch of `scroll` moves, in CSS pixels: 100, so the most a
/// call scrolls is more than the 800 px viewport.
pub(super) const NOTCH: u32 = 100;

/// How many notches one `scroll` may move, and how many it moves by
/// default, as Anthropic's toolset states.
pub(super) const SCROLL_NOTCHES: RangeInclusive<u8> = 1..=10;
pub(super) const DEFAULT_NOTCHES: u8 = 3;

/// How many matches `find` returns, as Anthropic's toolset states.
pub(super) const FIND_LIMIT: usize = 20;

/// The default `read_page` depth, as Anthropic's toolset states.
pub(super) const DEFAULT_DEPTH: usize = 15;

/// One browser tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Navigate,
    ReadPage,
    Find,
    GetPageText,
    Screenshot,
    Zoom,
    Scroll,
    ScrollTo,
    Wait,
    NewTab,
    ListTabs,
    SwitchTab,
    CloseTab,
}

impl Action {
    pub(super) const ALL: [Self; 13] = [
        Self::Navigate,
        Self::ReadPage,
        Self::Find,
        Self::GetPageText,
        Self::Screenshot,
        Self::Zoom,
        Self::Scroll,
        Self::ScrollTo,
        Self::Wait,
        Self::NewTab,
        Self::ListTabs,
        Self::SwitchTab,
        Self::CloseTab,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Navigate => "navigate",
            Self::ReadPage => "read_page",
            Self::Find => "find",
            Self::GetPageText => "get_page_text",
            Self::Screenshot => "screenshot",
            Self::Zoom => "zoom",
            Self::Scroll => "scroll",
            Self::ScrollTo => "scroll_to",
            Self::Wait => "wait",
            Self::NewTab => "new_tab",
            Self::ListTabs => "list_tabs",
            Self::SwitchTab => "switch_tab",
            Self::CloseTab => "close_tab",
        }
    }

    pub(super) fn description(self) -> String {
        let (min_notches, max_notches) = (SCROLL_NOTCHES.start(), SCROLL_NOTCHES.end());
        let others: Vec<&str> = Self::ALL
            .into_iter()
            .filter(|action| *action != Self::Navigate)
            .map(Self::name)
            .collect();
        match self {
            Self::Navigate => format!(
                "Load an http or https URL in the browser, or move through history with \"back\", \"forward\" or \"reload\". A URL without a scheme is https. Opens a tab when none is open. Returns once the page loads or its network goes quiet, at most {} s. The other browser tools ({}) load through tool_search.",
                NAVIGATION_LIMIT.as_secs(),
                others.join(", ")
            ),
            Self::ReadPage => format!(
                "Return the page's accessibility tree as text, each element tagged with a reference such as [ref_2]. With filter omitted, every element in the viewport; \"interactive\", only the viewport's controls; \"all\", also elements outside the viewport. depth caps the tree depth (default {DEFAULT_DEPTH}) and ref reads that element's subtree. Output is capped at {READ_LIMIT} bytes; narrow with depth, ref or filter."
            ),
            Self::Find => format!(
                "Find elements matching a description such as \"search field\" or \"add to cart button\", matched against their roles, names and values, and return up to {FIND_LIMIT} in read_page's format."
            ),
            Self::GetPageText => "Return the page's visible text as plain text: the main or article element's when the page has one, else the whole page's. Suited to articles and documentation.".to_owned(),
            Self::Screenshot => format!(
                "Capture the viewport ({}x{}) as an image.",
                VIEWPORT.width, VIEWPORT.height
            ),
            Self::Zoom => "Return a cropped, upscaled image of region [x0, y0, x1, y1], in viewport pixels, to read small text or controls.".to_owned(),
            Self::Scroll => format!(
                "Scroll at a viewport position, which scrolls the element under it. scroll_amount is in wheel notches of {NOTCH} px, {min_notches} to {max_notches}, default {DEFAULT_NOTCHES}."
            ),
            Self::ScrollTo => "Scroll a referenced element into view.".to_owned(),
            Self::Wait => format!(
                "Wait duration seconds, 0 to {WAIT_SECONDS}, such as for a page to update."
            ),
            Self::NewTab => "Open a blank tab and make it the current tab.".to_owned(),
            Self::ListTabs => "List the open tabs.".to_owned(),
            Self::SwitchTab => "Make tab_id the current tab.".to_owned(),
            Self::CloseTab => "Close tab_id.".to_owned(),
        }
    }

    pub(super) fn input_schema(self) -> Value {
        let tab_id = json!({
            "type": "string",
            "description": "The tab to use, such as \"tab-2\"; the current tab when omitted."
        });
        let (properties, required): (Value, &[&str]) = match self {
            Self::Navigate => (
                json!({
                    "url": {
                        "type": "string",
                        "description": "An http(s) URL, or \"back\", \"forward\" or \"reload\"."
                    },
                    "tab_id": tab_id,
                }),
                &["url"],
            ),
            Self::ReadPage => (
                json!({
                    "filter": { "type": "string", "enum": ["interactive", "all"] },
                    "depth": { "type": "integer", "minimum": 1, "default": DEFAULT_DEPTH },
                    "ref": { "type": "string", "description": "An element reference such as \"ref_2\"." },
                    "tab_id": tab_id,
                }),
                &[],
            ),
            Self::Find => (
                json!({
                    "query": { "type": "string", "description": "What to find, in plain words." },
                    "tab_id": tab_id,
                }),
                &["query"],
            ),
            Self::GetPageText | Self::Screenshot => (json!({ "tab_id": tab_id }), &[]),
            Self::Zoom => (
                json!({
                    "region": {
                        "type": "array",
                        "items": { "type": "integer" },
                        "minItems": 4,
                        "maxItems": 4,
                        "description": "[x0, y0, x1, y1] in viewport pixels."
                    },
                    "tab_id": tab_id,
                }),
                &["region"],
            ),
            Self::Scroll => (
                json!({
                    "target": coordinate_target(),
                    "scroll_direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
                    "scroll_amount": {
                        "type": "integer",
                        "minimum": SCROLL_NOTCHES.start(),
                        "maximum": SCROLL_NOTCHES.end(),
                        "default": DEFAULT_NOTCHES
                    },
                    "tab_id": tab_id,
                }),
                &["target", "scroll_direction"],
            ),
            Self::ScrollTo => (
                json!({ "target": ref_target(), "tab_id": tab_id }),
                &["target"],
            ),
            Self::Wait => (
                json!({
                    "duration": { "type": "number", "minimum": 0, "maximum": WAIT_SECONDS },
                    "tab_id": tab_id,
                }),
                &["duration"],
            ),
            Self::NewTab | Self::ListTabs => (json!({}), &[]),
            Self::SwitchTab | Self::CloseTab => (
                json!({ "tab_id": { "type": "string", "description": "Such as \"tab-2\"." } }),
                &["tab_id"],
            ),
        };
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        })
    }
}

fn coordinate_target() -> Value {
    json!({
        "type": "object",
        "properties": {
            "type": { "const": "coordinate" },
            "x": { "type": "integer" },
            "y": { "type": "integer" },
        },
        "required": ["type", "x", "y"],
        "additionalProperties": false,
    })
}

fn ref_target() -> Value {
    json!({
        "type": "object",
        "properties": {
            "type": { "const": "ref" },
            "ref": { "type": "string", "description": "An element reference such as \"ref_2\"." },
        },
        "required": ["type", "ref"],
        "additionalProperties": false,
    })
}
