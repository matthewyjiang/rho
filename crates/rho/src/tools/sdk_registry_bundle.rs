//! The contract a feature's tools join a session's tool set through.

use std::{future::Future, pin::Pin, sync::Arc};

use rho_sdk::tool::Tool;

use super::super::code_mode::ContextExposure;

/// A feature-owned group of tools and any resources they need.
///
/// Bundles keep lifecycle ownership in the feature that creates each tool. The
/// boxed future is `Send` so callers can shut bundles down from async runtimes.
pub(crate) trait ToolBundle: Send + Sync {
    fn tools(&self) -> &[Arc<dyn Tool>];

    /// How every tool in this bundle reaches model context. Owners of large
    /// generated catalogs and rarely used built-ins return
    /// [`ContextExposure::Hidden`].
    fn context_exposure(&self) -> ContextExposure {
        ContextExposure::Direct
    }

    /// This bundle's line in the system prompt's "More tools" list, which
    /// tells the model of built-in [`ContextExposure::Hidden`] tools it
    /// calls through `codemode`. `None` for direct tools, for catalogs the
    /// prompt lists by source (MCP servers, OpenAPI sources), and for tools
    /// a skill tells the model of (`mcp_reload`, `mcp_request_secret`).
    fn script_only_summary(&self) -> Option<&str> {
        None
    }

    fn shutdown(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }
}

/// A bundle for features which need no shutdown work.
pub(crate) struct StaticToolBundle {
    tools: Vec<Arc<dyn Tool>>,
    /// The "More tools" line of a bundle reached only through `codemode`.
    script_only: Option<String>,
}

impl StaticToolBundle {
    pub(crate) fn new(tools: Vec<Arc<dyn Tool>>) -> Self {
        Self {
            tools,
            script_only: None,
        }
    }

    /// Tools reached only through `codemode`, which the system prompt's
    /// "More tools" list names with `summary`.
    pub(crate) fn script_only(tools: Vec<Arc<dyn Tool>>, summary: impl Into<String>) -> Self {
        Self {
            tools,
            script_only: Some(summary.into()),
        }
    }
}

impl ToolBundle for StaticToolBundle {
    fn tools(&self) -> &[Arc<dyn Tool>] {
        &self.tools
    }

    fn context_exposure(&self) -> ContextExposure {
        match self.script_only {
            Some(_) => ContextExposure::Hidden,
            None => ContextExposure::Direct,
        }
    }

    fn script_only_summary(&self) -> Option<&str> {
        self.script_only.as_deref()
    }
}
