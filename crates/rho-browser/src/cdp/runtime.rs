//! The `Runtime` domain.
//!
//! Its commands work without [`Enable`], which a page can notice.

use super::{Command, Empty, EventKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A JavaScript world in a frame, such as one from
/// [`CreateIsolatedWorld`](super::page::CreateIsolatedWorld).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ExecutionContextId(pub i64);

/// `Runtime.evaluate`: runs an expression and returns its value.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Evaluate {
    pub expression: String,
    /// Where to run it; the page's own world when `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_id: Option<ExecutionContextId>,
    /// Return the value itself as JSON rather than a handle to it.
    pub return_by_value: bool,
    /// Wait for a promise the expression returns and return what it
    /// resolves to.
    pub await_promise: bool,
    /// Milliseconds after which the page stops running the expression, so
    /// a script that never yields cannot keep its tab busy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evaluated {
    pub result: RemoteObject,
    /// Set when the expression threw.
    #[serde(default)]
    pub exception_details: Option<ExceptionDetails>,
}

impl Command for Evaluate {
    const METHOD: &'static str = "Runtime.evaluate";
    type Response = Evaluated;
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteObject {
    /// The value's JavaScript type, such as `string`, `object` or
    /// `undefined`.
    #[serde(default, rename = "type")]
    pub kind: String,
    /// The value, when it was returned by value. `undefined`, and values
    /// JSON cannot hold, have none.
    #[serde(default)]
    pub value: Option<Value>,
    /// A value JSON cannot hold, as text: `NaN`, `-0`, `Infinity`, or a
    /// bigint such as `1n`.
    #[serde(default)]
    pub unserializable_value: Option<String>,
    /// The value as the console would show it, for some values.
    #[serde(default)]
    pub description: Option<String>,
    /// A handle to the object, when it was returned by reference. It holds
    /// the object until [`ReleaseObject`] or its world goes away.
    #[serde(default)]
    pub object_id: Option<RemoteObjectId>,
}

/// A handle to an object in a JavaScript world.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RemoteObjectId(pub String);

/// `Runtime.callFunctionOn`: calls a function with an object as `this`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallFunctionOn {
    /// The function's source, such as `function (x) { return this.id; }`.
    pub function_declaration: String,
    pub object_id: RemoteObjectId,
    pub arguments: Vec<CallArgument>,
    pub return_by_value: bool,
    pub await_promise: bool,
}

/// An argument to [`CallFunctionOn`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CallArgument {
    Value(Value),
    /// An object in the same world.
    ObjectId(RemoteObjectId),
}

impl Command for CallFunctionOn {
    const METHOD: &'static str = "Runtime.callFunctionOn";
    type Response = Evaluated;
}

/// `Runtime.releaseObject`: lets go of a handle.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseObject {
    pub object_id: RemoteObjectId,
}

impl Command for ReleaseObject {
    const METHOD: &'static str = "Runtime.releaseObject";
    type Response = super::Empty;
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExceptionDetails {
    pub text: String,
    /// What was thrown, such as an `Error` whose description holds its
    /// message and stack.
    #[serde(default)]
    pub exception: Option<RemoteObject>,
    #[serde(default)]
    pub url: Option<String>,
    /// From 0, as is `column_number`.
    #[serde(default)]
    pub line_number: Option<i64>,
    #[serde(default)]
    pub column_number: Option<i64>,
}

/// `Runtime.enable`: send [`ExceptionThrown`] for each exception, and first
/// for up to the last 1,000 messages and exceptions of the current document
/// (chrome-headless-shell 158). A page can tell that this is on, and that
/// it was: it formats the stack of each error the page logged or threw.
#[derive(Debug, Clone, Serialize)]
pub struct Enable {}

impl Command for Enable {
    const METHOD: &'static str = "Runtime.enable";
    type Response = Empty;
}

/// `Runtime.disable`: ends what [`Enable`] started.
#[derive(Debug, Clone, Serialize)]
pub struct Disable {}

impl Command for Disable {
    const METHOD: &'static str = "Runtime.disable";
    type Response = Empty;
}

/// `Runtime.runIfWaitingForDebugger`: lets a target go that auto-attach
/// paused as it opened.
#[derive(Debug, Clone, Serialize)]
pub struct RunIfWaitingForDebugger {}

impl Command for RunIfWaitingForDebugger {
    const METHOD: &'static str = "Runtime.runIfWaitingForDebugger";
    type Response = Empty;
}

/// `Runtime.exceptionThrown`: an exception no script caught, or a promise
/// rejection none handled. Sent only while [`Enable`] is on.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExceptionThrown {
    /// Milliseconds since the Unix epoch.
    pub timestamp: f64,
    pub exception_details: ExceptionDetails,
}

impl EventKind for ExceptionThrown {
    const METHOD: &'static str = "Runtime.exceptionThrown";
}
