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
pub struct RemoteObject {
    /// The value, when it was returned by value.
    #[serde(default)]
    pub value: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ExceptionDetails {
    pub text: String,
}
