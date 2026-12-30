//! The error a script gets for a tool name the session does not register,
//! and the registered name it most likely meant.
//!
//! A proxy between Rho and the model can rename the tools the model sees
//! (CLIProxyAPI declares `process` as `mcp__great_regular__remind_process`
//! and maps calls back), so a model may write that name in a script, where
//! nothing maps it. Rho never learns the renaming, so the error only
//! suggests: a wrong guess costs one retry.

use std::fmt;

use super::exposure::is_orchestration_tool;

/// A nested call to a name that is not a script tool.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum UnknownTool {
    /// `codemode` or `tool_search`: a script cannot run a script or search
    /// for itself; it calls `call_tool` and `search_tools` instead.
    SelfCall(String),
    Unregistered {
        requested: String,
        /// The one registered name that ends the requested one after a `_`
        /// (which covers `__`), or `None` when none or several do.
        suggestion: Option<String>,
    },
}

impl UnknownTool {
    /// `Ok` when `requested` is registered; otherwise the error: a self-call
    /// for `codemode` or `tool_search`, else an unregistered name, with a
    /// suggestion when exactly one registered name is a delimited suffix of
    /// `requested`.
    pub(super) fn check<'a>(
        requested: &str,
        registered: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), Self> {
        if is_orchestration_tool(requested) {
            return Err(Self::SelfCall(requested.to_owned()));
        }
        let mut suffixes = Vec::new();
        for name in registered {
            if name == requested {
                return Ok(());
            }
            let delimited = requested
                .strip_suffix(name)
                .is_some_and(|head| head.ends_with('_'));
            if delimited {
                suffixes.push(name);
            }
        }
        Err(Self::Unregistered {
            requested: requested.to_owned(),
            suggestion: match suffixes[..] {
                [only] => Some(only.to_owned()),
                _ => None,
            },
        })
    }
}

impl fmt::Display for UnknownTool {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SelfCall(name) => write!(
                formatter,
                "a script cannot call `{name}`; it calls tools with `call_tool` and finds them with `search_tools`"
            ),
            Self::Unregistered {
                requested,
                suggestion,
            } => {
                write!(
                    formatter,
                    "tool '{requested}' is not registered; scripts call tools by the names `list_tools()` returns, which can differ from the names your tools are declared under"
                )?;
                match suggestion {
                    Some(name) => write!(formatter, ". Did you mean `{name}`?"),
                    None => Ok(()),
                }
            }
        }
    }
}

impl std::error::Error for UnknownTool {}

#[cfg(test)]
#[path = "unknown_tool_tests.rs"]
mod tests;
