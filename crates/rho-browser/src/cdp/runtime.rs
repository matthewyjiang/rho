//! The `Runtime` domain.

use super::Command;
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
    /// The value, when it was returned by value.
    #[serde(default)]
    pub value: Option<Value>,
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

/// An argument to [`CallFunctionOn`], passed by value.
#[derive(Debug, Clone, Serialize)]
pub struct CallArgument {
    pub value: Value,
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
pub struct ExceptionDetails {
    pub text: String,
}
