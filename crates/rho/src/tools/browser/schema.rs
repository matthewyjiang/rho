//! Each browser tool's name, description and input schema, after the
//! members of Anthropic's `browser_toolset_20260801`, which current models
//! are trained on.

use super::keys::SELECT_ALL;
use super::text::READ_LIMIT;
use crate::browser::config::BrowserConfig;
use crate::browser::VIEWPORT;
use serde_json::{json, Value};
use std::ops::RangeInclusive;
use std::time::Duration;

/// How long `navigate` waits for a page. Pages here were ready in 56 ms to
/// 1 s (Wikipedia, GitHub, Hacker News; chrome-headless-shell 158, Linux),
/// and 30 s is also the longest `wait` Anthropic's toolset offers.
pub(super) const NAVIGATION_LIMIT: Duration = Duration::from_secs(30);

/// How long `javascript_exec` waits for its script, and a promise it
/// returns: as long as any other call to the browser.
pub(super) const SCRIPT_LIMIT: Duration = super::tabs::CALL_LIMIT;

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

/// How many times one `key` call may press its keys, as Anthropic's
/// toolset states.
pub(super) const KEY_REPEAT: RangeInclusive<u8> = 1..=100;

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
    LeftClick,
    RightClick,
    MiddleClick,
    DoubleClick,
    TripleClick,
    Hover,
    Type,
    Key,
    FormInput,
    Wait,
    NewTab,
    ListTabs,
    SwitchTab,
    CloseTab,
    ReadConsole,
    ReadNetwork,
    JavascriptExec,
    FileUpload,
}

impl Action {
    pub(super) const ALL: [Self; 26] = [
        Self::Navigate,
        Self::ReadPage,
        Self::Find,
        Self::GetPageText,
        Self::Screenshot,
        Self::Zoom,
        Self::Scroll,
        Self::ScrollTo,
        Self::LeftClick,
        Self::RightClick,
        Self::MiddleClick,
        Self::DoubleClick,
        Self::TripleClick,
        Self::Hover,
        Self::Type,
        Self::Key,
        Self::FormInput,
        Self::Wait,
        Self::NewTab,
        Self::ListTabs,
        Self::SwitchTab,
        Self::CloseTab,
        Self::ReadConsole,
        Self::ReadNetwork,
        Self::JavascriptExec,
        Self::FileUpload,
    ];

    /// The tools a session with `[browser]` as `config` is offered: all
    /// but `javascript_exec` and `file_upload`, each of which only its own
    /// key turns on.
    pub(super) fn offered(config: &BrowserConfig) -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|action| match action {
                Self::JavascriptExec => config.javascript_exec,
                Self::FileUpload => config.upload_dir.is_some(),
                _ => true,
            })
            .collect()
    }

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
            Self::LeftClick => "left_click",
            Self::RightClick => "right_click",
            Self::MiddleClick => "middle_click",
            Self::DoubleClick => "double_click",
            Self::TripleClick => "triple_click",
            Self::Hover => "hover",
            Self::Type => "type",
            Self::Key => "key",
            Self::FormInput => "form_input",
            Self::Wait => "wait",
            Self::NewTab => "new_tab",
            Self::ListTabs => "list_tabs",
            Self::SwitchTab => "switch_tab",
            Self::CloseTab => "close_tab",
            Self::ReadConsole => "read_console",
            Self::ReadNetwork => "read_network",
            Self::JavascriptExec => "javascript_exec",
            Self::FileUpload => "file_upload",
        }
    }

    /// The browser's "More tools" line: `navigate`, which
    /// [`Self::offered`] always offers, then the first few tab tools by
    /// name, since a script's `list_tools()` names them all.
    pub(super) fn summary(offered: &[Self]) -> String {
        const NAMED: usize = 4;
        let others: Vec<&str> = offered
            .iter()
            .filter(|action| **action != Self::Navigate)
            .map(|action| action.name())
            .collect();
        let named = others
            .iter()
            .take(NAMED)
            .map(|name| format!("`{name}`"))
            .collect::<Vec<_>>()
            .join(", ");
        match others.len().saturating_sub(NAMED) {
            0 => format!("the browser: `navigate` loads a URL, and {named} act on its tabs"),
            more => format!(
                "the browser: `navigate` loads a URL, and {named} and {more} more act on its tabs"
            ),
        }
    }

    /// What the model is told the tool does.
    pub(super) fn description(self) -> String {
        let (min_notches, max_notches) = (SCROLL_NOTCHES.start(), SCROLL_NOTCHES.end());
        match self {
            Self::Navigate => format!(
                "Load an http or https URL in the browser, or move through history with \"back\", \"forward\" or \"reload\". A URL without a scheme is https. Opens a tab when none is open. Returns once the page loads or its network goes quiet, or on a page that keeps loading, some seconds after its text is there, and says what is still missing; at most {} s.",
                NAVIGATION_LIMIT.as_secs(),
            ),
            Self::ReadPage => format!(
                "Return the page's accessibility tree as text, each element tagged with a reference such as [ref_2]. With filter omitted, every element in the viewport; \"interactive\", only the viewport's controls; \"all\", also elements outside the viewport. What a frame shows is nested under its line, which names its origin (from \"https://pay.example\") if not the page's; a long one is cut, and its ref reads all of it. depth caps the tree depth (default {DEFAULT_DEPTH}) and ref reads that element's subtree. Output is capped at {READ_LIMIT} bytes; narrow with depth, ref or filter."
            ),
            Self::Find => format!(
                "Find elements matching a description such as \"search field\" or \"add to cart button\", matched against their roles, names and values, in frames too, and return up to {FIND_LIMIT} in read_page's format."
            ),
            Self::GetPageText => "Return the page's visible text as plain text: the main or article element's when the page has one, else the whole page's. Leaves frames out and says how many. Suited to articles and documentation.".to_owned(),
            Self::Screenshot => format!(
                "Capture the viewport ({}x{}) as an image.",
                VIEWPORT.width, VIEWPORT.height
            ),
            Self::Zoom => "Return a cropped, upscaled image of region [x0, y0, x1, y1], in viewport pixels, to read small text or controls.".to_owned(),
            Self::Scroll => format!(
                "Scroll at a viewport position, which scrolls the element under it. scroll_amount is in wheel notches of {NOTCH} px, {min_notches} to {max_notches}, default {DEFAULT_NOTCHES}."
            ),
            Self::ScrollTo => "Scroll a referenced element into view.".to_owned(),
            Self::LeftClick => format!(
                "Left-click a viewport coordinate or a referenced element. A referenced element is scrolled into view and clicked at its center, and the click fails if another element covers it there. modifiers is a chord held during the click, such as \"shift\" or \"ctrl+shift\". Returns once the page has acted on the click, or when it starts a navigation, once the next page loads or can be read, as navigate does, at most {} s.",
                NAVIGATION_LIMIT.as_secs()
            ),
            Self::RightClick => "Right-click a coordinate or element, as left_click does.".to_owned(),
            Self::MiddleClick => "Middle-click a coordinate or element, as left_click does.".to_owned(),
            Self::DoubleClick => "Double left-click a coordinate or element, as left_click does.".to_owned(),
            Self::TripleClick => "Triple left-click a coordinate or element, as left_click does, which typically selects a line or paragraph.".to_owned(),
            Self::Hover => "Move the pointer over a coordinate or element without clicking.".to_owned(),
            Self::Type => "Type a literal string at the current focus. A line break presses Enter.".to_owned(),
            Self::Key => format!(
                "Press a key or chord: a single key (\"Enter\"), a chord joined with + (\"{SELECT_ALL}\" to select all), or a space-separated sequence (\"Backspace Backspace\"). repeat is {} to {}, default 1.",
                KEY_REPEAT.start(),
                KEY_REPEAT.end()
            ),
            Self::FormInput => "Set a form element's value directly: true or false for a checkbox or radio button, an option's value or visible text for a select, and text for other fields.".to_owned(),
            Self::Wait => format!(
                "Wait duration seconds, 0 to {WAIT_SECONDS}, such as for a page to update."
            ),
            Self::NewTab => "Open a blank tab and make it the current tab.".to_owned(),
            Self::ListTabs => "List the open tabs, including any a page opened.".to_owned(),
            Self::SwitchTab => "Make tab_id the current tab.".to_owned(),
            Self::CloseTab => "Close tab_id.".to_owned(),
            Self::ReadConsole => format!(
                "Return what the tab's pages logged since it opened, oldest first: console messages, uncaught exceptions and unhandled rejections with their message, and the browser's own errors, such as a failed load. Each has its time, place and document. An exception has no stack, and a rejection no place, nor a reason when that is an object other than an error. stacks: true adds the stacks for the documents shown now, but a page can then notice that a tool reads it, so use it only when the message and place are not enough. Credentials are hidden. Output is capped at {READ_LIMIT} bytes."
            ),
            Self::ReadNetwork => format!(
                "Return the requests the tab's pages made since it opened, one line each: id, method, status or failure, type, size, time and URL. With request_id, that request's headers and bodies, or a WebSocket's messages. Credentials are hidden. Output is capped at {READ_LIMIT} bytes."
            ),
            Self::JavascriptExec => format!(
                "Run text as JavaScript in the page, with the page's own privileges, and return the value of its last expression as text. Write an expression, not a return statement; a promise it returns is awaited, at most {} s.",
                SCRIPT_LIMIT.as_secs()
            ),
            Self::FileUpload => "Set the files of a file input (<input type=\"file\">) a ref names to paths in the upload directory, absolute or relative to it. Only files inside that directory can be uploaded.".to_owned(),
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
            Self::LeftClick
            | Self::RightClick
            | Self::MiddleClick
            | Self::DoubleClick
            | Self::TripleClick => (
                json!({
                    "target": target(),
                    "modifiers": {
                        "type": "string",
                        "description": "Keys held during the click, such as \"shift\" or \"ctrl+shift\"."
                    },
                    "tab_id": tab_id,
                }),
                &["target"],
            ),
            Self::Hover => (json!({ "target": target(), "tab_id": tab_id }), &["target"]),
            Self::Type => (
                json!({ "text": { "type": "string" }, "tab_id": tab_id }),
                &["text"],
            ),
            Self::Key => (
                json!({
                    "text": {
                        "type": "string",
                        "description": format!("A key (\"Enter\"), a chord (\"{SELECT_ALL}\" to select all) or keys separated by spaces (\"Backspace Backspace\").")
                    },
                    "repeat": {
                        "type": "integer",
                        "minimum": KEY_REPEAT.start(),
                        "maximum": KEY_REPEAT.end(),
                        "default": 1
                    },
                    "tab_id": tab_id,
                }),
                &["text"],
            ),
            Self::FormInput => (
                json!({
                    "target": ref_target(),
                    "value": { "type": ["string", "number", "boolean"] },
                    "tab_id": tab_id,
                }),
                &["target", "value"],
            ),
            Self::Wait => (
                json!({
                    "duration": { "type": "number", "minimum": 0, "maximum": WAIT_SECONDS },
                    "tab_id": tab_id,
                }),
                &["duration"],
            ),
            Self::JavascriptExec => (
                json!({
                    "text": { "type": "string", "description": "JavaScript whose last expression's value is returned." },
                    "tab_id": tab_id,
                }),
                &["text"],
            ),
            Self::FileUpload => (
                json!({
                    "target": ref_target(),
                    "paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 1,
                        "description": "Files in the upload directory, absolute or relative to it."
                    },
                    "tab_id": tab_id,
                }),
                &["target", "paths"],
            ),
            Self::ReadConsole => (
                json!({
                    "level": {
                        "type": "string",
                        "enum": ["debug", "info", "warning", "error"],
                        "description": "Only this level and worse; all when omitted."
                    },
                    "text": { "type": "string", "description": "Only entries containing this, in any case, not counting \"in frame\" and the address after it." },
                    "after": { "type": "integer", "minimum": 0, "description": "Only what is new since an earlier read, which gave this number." },
                    "stacks": { "type": "boolean", "default": false },
                    "tab_id": tab_id,
                }),
                &[],
            ),
            Self::ReadNetwork => (
                json!({
                    "request_id": { "type": "integer", "description": "Read this one request in full. The other filters do not apply." },
                    "failed": { "type": "boolean", "default": false, "description": "Only requests that failed or got a status of 400 or more." },
                    "type": { "type": "string", "description": "Such as \"document\", \"script\", \"fetch\", \"xhr\" or \"websocket\"." },
                    "text": { "type": "string", "description": "Only requests whose line contains this, in any case, not counting \"in frame\" and the address after it." },
                    "after": { "type": "integer", "minimum": 0, "description": "Only what is new or changed since an earlier read, which gave this number." },
                    "tab_id": tab_id,
                }),
                &[],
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

/// A coordinate or a ref.
fn target() -> Value {
    json!({ "oneOf": [coordinate_target(), ref_target()] })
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

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
