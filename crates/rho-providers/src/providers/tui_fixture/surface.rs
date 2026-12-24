//! `fixture surface` prompts: the `ui` tool shows an A2UI surface.

use rho_sdk::{
    model::{ModelRequest, ModelResponse},
    ProviderError,
};
use serde_json::{json, Value};

use super::{completed, completed_tool_call, release, tool_result};

const CALL_ID: &str = "tui-fixture-surface";

/// The words the model input opens a surface action with.
const ACTED: &str = "The user acted on surface `";

/// The prompt whose second `ui` call, once released, takes the only control
/// of its surface away, in a turn that then goes on until it is aborted.
const REPLACED: &str = "fixture surface replaced";

const REPLACE_CALL_ID: &str = "tui-fixture-surface-replace";

const REPLACE_RELEASE: &str = ".rho-fixture-release-surface-replace";

const SIGNUP_OPEN: &str = r#"label = Text("Sign up")
root = Button(label, "primary", Event("join"))"#;

const SIGNUP_CLOSED: &str = r#"surface("fixture", update=true)
label = Text("Signup is closed.")
root = Card(label)"#;

/// A form whose `ui` call waits for the user's action.
const FORM: &str = r#"$/name = "Ada"
$/notify = false
$/plan = ["free"]
$/seats = 3
root = Card(Column([
  Text("**Team signup**"),
  Text("Fill this in, then submit.", "caption"),
  TextField("Name", $/name, checks=[?required("a name is required")]),
  CheckBox("Email me updates", $/notify),
  ChoicePicker(label="Plan", variant="mutuallyExclusive", options=[{label: "Free", value: "free"}, {label: "Pro", value: "pro"}], value=$/plan),
  Slider(label="Seats", min=1, max=10, value=$/seats),
  Row([
    Button(Text("Cancel"), action=Event("cancel")),
    Button(Text("Submit"), "primary", Event("submit", {name: $/name, notify: $/notify, plan: $/plan, seats: $/seats}))
  ])
]))"#;

/// Every kind of component, on a surface whose call returns at once.
const GALLERY: &str = r#"$/when = "2026-01-31"
$/tags = ["rust"]
$/note = ""
$/secret = "hunter2"
$/files = [{name: "main.rs"}, {name: "lib.rs"}]
root = Column([
  Row([Icon("info"), Text("**Component gallery**")]),
  Divider(),
  Tabs([
    {title: "Inputs", child: Column([
      DateTimeInput(value=$/when, enableDate=true, label="Due"),
      ChoicePicker(label="Tags", variant="multipleSelection", options=[{label: "Rust", value: "rust"}, {label: "Go", value: "go"}, {label: "Zig", value: "zig"}], value=$/tags, displayStyle="chips"),
      TextField("Note", $/note, "Anything to add?", "longText"),
      TextField("Token", $/secret, variant="obscured")
    ])},
    {title: "Media", child: Column([
      Image("https://example.com/diagram.png", "Architecture diagram"),
      Video("https://example.com/demo.mp4"),
      AudioPlayer("https://example.com/notes.mp3", "Voice notes")
    ])}
  ]),
  List(_template($/files, Text($name))),
  Modal(Button(Text("Details"), "borderless", Event("details")), Text("Shown once the modal opens.")),
  Collapsible(formatString("Changes due ${/when}"), Text("The selected tags will be applied."), actions=[
    Button(Text("Docs"), "borderless", openUrl("https://example.com/docs")),
    Button(Text("Apply"), "primary", Event("apply", {when: $/when, tags: $/tags}))
  ])
])"#;

/// A long list, whose data [`items`] writes.
const ITEMS: &str = r#"
root = Items($/items, "title", state="state", level="level", ask="ask", line=[{path: "site"}, {path: "hours", label: "Backup", unit: " h"}],
  details=details, answer=Event("answer", {item: $id}), filter=[{label: "Site", path: "site"}], sort=[{label: "Title", path: "title"}], search=["title", "site"])
details = Facts([{label: "Site", path: "site"}, {label: "Backup", path: "hours", unit: " h"}, {label: "Alarm", path: "alarm"}])"#;

/// Two items that need the user, and 28 that run.
fn items() -> String {
    let item = |at: usize| {
        let site = ["Oslo", "Bern", "York"][at % 3];
        let rest = match at {
            7 => {
                r#"state: "failed", level: "critical", alarm: true, ask: {text: "Move the samples?", options: ["Move", "Keep"]}"#
            }
            20 => r#"state: "failed", level: "low""#,
            _ => r#"state: "running""#,
        };
        format!(r#"{{id: "f{at}", title: "Freezer {at}", site: "{site}", hours: {at}, {rest}}}"#)
    };
    let items: Vec<String> = (0..30).map(item).collect();
    format!("$/items = [{}]{ITEMS}", items.join(", "))
}

fn block(prompt: &str) -> Option<(String, bool)> {
    let (express, wait) = match prompt {
        "fixture surface" => (FORM.to_owned(), /*wait*/ true),
        REPLACED => (SIGNUP_OPEN.to_owned(), /*wait*/ false),
        "fixture surface gallery" => (GALLERY.to_owned(), /*wait*/ false),
        "fixture surface items" => (items(), /*wait*/ true),
        _ => return None,
    };
    Some((express, wait))
}

/// Holds a [`REPLACED`] prompt's second call until the PTY releases it, and
/// the reply after it until the turn is aborted.
pub(super) async fn hold(prompt: &str, request: &ModelRequest<'_>) -> Result<(), ProviderError> {
    if prompt != REPLACED || tool_result(request, CALL_ID).is_none() {
        return Ok(());
    }
    if tool_result(request, REPLACE_CALL_ID).is_none() {
        return release::wait_for_release_or_cancel(REPLACE_RELEASE, &request.cancellation).await;
    }
    request.cancellation.cancelled().await;
    Err(ProviderError::interrupted("fixture provider cancelled"))
}

/// The next `ui` call of a `fixture surface` prompt. `None` for another
/// prompt, or once its calls returned.
pub(super) fn call(
    prompt: &str,
    request: &ModelRequest<'_>,
) -> Option<Result<ModelResponse, ProviderError>> {
    let (express, wait) = block(prompt)?;
    if tool_result(request, CALL_ID).is_some() {
        let replaces = prompt == REPLACED && tool_result(request, REPLACE_CALL_ID).is_none();
        return replaces.then(|| {
            completed_tool_call(
                REPLACE_CALL_ID,
                "ui",
                json!({"express": SIGNUP_CLOSED, "surface": "fixture"}),
            )
        });
    }
    Some(completed_tool_call(
        CALL_ID,
        "ui",
        json!({"express": express, "surface": "fixture", "wait": wait}),
    ))
}

/// The reply to a `ui` call's result, or to an action the user took after
/// the call returned: what the model read, short enough for one screen row.
pub(super) fn completion(
    request: &ModelRequest<'_>,
    prompt: &str,
) -> Option<Result<ModelResponse, ProviderError>> {
    if let Some(result) = tool_result(request, CALL_ID) {
        return Some(completed(match serde_json::from_str(&result.content) {
            Ok(action) => format!("surface call returned: {}", summary(&action)),
            Err(_) => format!("surface call failed: {}", result.content),
        }));
    }
    let (_, action) = prompt.split_once(ACTED)?.1.split_once("\n\n")?;
    let action = serde_json::from_str(action.lines().next()?).ok()?;
    Some(completed(format!(
        "surface action delivered: {}",
        summary(&action)
    )))
}

/// An action as `name key=value ...`, or a call's other result as it is.
fn summary(action: &Value) -> String {
    let Some(name) = action.get("name").and_then(Value::as_str) else {
        return action.to_string();
    };
    let context = action.get("context").and_then(Value::as_object);
    std::iter::once(name.to_owned())
        .chain(
            context
                .into_iter()
                .flatten()
                .map(|(key, value)| format!("{key}={value}")),
        )
        .collect::<Vec<_>>()
        .join(" ")
}
