use rho_sdk::{
    tool::{
        OperationKind, PreparedToolInvocation, Tool, ToolError, ToolErrorKind, ToolInvocation,
        ToolMetadata, ToolOutput, ToolPreparationContext, ToolPrepareFuture, ToolSecurity,
    },
    CapabilityKind, CapabilityRequest, CapabilitySource, NetworkTarget,
};

use rho_tools::tool::Tool as LegacyTool;

use super::{Audience, WebSearch};

const WEB_SEARCH_TOOL: &str = "web_search";
/// Has a search read the pages it finds. A channel's reads them only with
/// `fetch_content`, which asks before each whether it still may.
const INCLUDE_CONTENT: &str = "includeContent";

pub(in crate::tools) struct SdkWebSearch {
    inner: WebSearch,
    max_output_bytes: usize,
    audience: Audience,
}

impl SdkWebSearch {
    pub(in crate::tools) fn new(
        inner: WebSearch,
        max_output_bytes: usize,
        audience: Audience,
    ) -> Self {
        Self {
            inner,
            max_output_bytes,
            audience,
        }
    }

    async fn execute(
        &self,
        mut arguments: serde_json::Value,
        context: &rho_sdk::tool::AuthorizedToolContext,
    ) -> Result<ToolOutput, ToolError> {
        if self.audience == Audience::Channel {
            remove_key(&mut arguments, INCLUDE_CONTENT);
        }
        let execution = self.inner.search(arguments, self.max_output_bytes);
        let output = tokio::select! {
            result = execution => result,
            () = context.cancellation().cancelled() => return Err(ToolError::cancelled()),
        }
        .map_err(|error| self.audience.failed(map_legacy_error(error)))?;
        output
            .map_text(|text| self.audience.shown(text))
            .into_tool_output(metadata())
    }
}

impl Tool for SdkWebSearch {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        let mut spec = self.inner.spec();
        if self.audience == Audience::Channel {
            remove_key(&mut spec.input_schema["properties"], INCLUDE_CONTENT);
        }
        spec
    }

    fn security(&self) -> ToolSecurity {
        ToolSecurity::built_in([CapabilityKind::Network])
    }

    fn output_schema(&self) -> Option<serde_json::Value> {
        Some(rho_tools::output_schema::<super::adapters::WebSearchOutput>())
    }

    fn start_metadata(&self, _arguments: &serde_json::Value) -> ToolMetadata {
        metadata()
    }

    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        let arguments = invocation.into_arguments();
        Box::pin(async move {
            let capability = CapabilityRequest::network(
                NetworkTarget::ToolManaged,
                CapabilitySource::built_in_tool(WEB_SEARCH_TOOL),
            );
            Ok(PreparedToolInvocation::resource_aware(
                [],
                [capability],
                metadata(),
                move |context| Box::pin(async move { self.execute(arguments, &context).await }),
            ))
        })
    }
}

fn remove_key(object: &mut serde_json::Value, key: &str) {
    if let Some(object) = object.as_object_mut() {
        object.remove(key);
    }
}

fn metadata() -> ToolMetadata {
    ToolMetadata::new().operation(OperationKind::Network)
}

fn map_legacy_error(error: rho_tools::tool::ToolError) -> ToolError {
    match error {
        rho_tools::tool::ToolError::InvalidArguments(error) => {
            ToolError::new(ToolErrorKind::InvalidArguments, error.to_string())
        }
        rho_tools::tool::ToolError::Cancelled => ToolError::cancelled(),
        error => ToolError::new(ToolErrorKind::Execution, error.to_string()),
    }
}
