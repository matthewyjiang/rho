use rho_sdk::tool::{
    OperationKind, PreparedToolInvocation, Tool, ToolError, ToolErrorKind, ToolInvocation,
    ToolMetadata, ToolOutput, ToolPreparationContext, ToolPrepareFuture, ToolResource,
    ToolResourceAccess, ToolSecurity,
};
use rho_sdk::{CapabilityKind, CapabilityRequest, CapabilitySource, NetworkTarget};
use rho_tools::tool::Tool as LegacyTool;

use super::{adapters::GetSearchContentArgs, storage::WebAccessStore, Audience, GetSearchContent};

pub(crate) struct SdkGetSearchContent {
    max_output_bytes: usize,
    inner: GetSearchContent,
    audience: Audience,
}

impl SdkGetSearchContent {
    pub(crate) fn new(max_output_bytes: usize, store: WebAccessStore, audience: Audience) -> Self {
        Self {
            max_output_bytes,
            inner: GetSearchContent::new(store),
            audience,
        }
    }

    fn execute(&self, args: GetSearchContentArgs) -> Result<ToolOutput, ToolError> {
        let result = self
            .inner
            .execute(args, self.max_output_bytes, String::new())
            .map_err(map_legacy_error)?;
        if result.is_failure() {
            return Err(ToolError::new(ToolErrorKind::Execution, result.content));
        }
        Ok(ToolOutput::text(self.audience.shown(result.content)).metadata(metadata()))
    }
}

impl Tool for SdkGetSearchContent {
    fn spec(&self) -> rho_sdk::model::ToolSpec {
        self.inner.spec()
    }

    fn security(&self) -> ToolSecurity {
        match self.audience {
            Audience::Owner => ToolSecurity::built_in([]),
            Audience::Channel => ToolSecurity::built_in([CapabilityKind::Network]),
        }
    }

    fn start_metadata(&self, _arguments: &serde_json::Value) -> ToolMetadata {
        metadata()
    }

    fn prepare<'a>(
        &'a self,
        invocation: ToolInvocation,
        _context: ToolPreparationContext,
    ) -> ToolPrepareFuture<'a> {
        let args = parse_args(invocation.into_arguments());
        Box::pin(async move {
            let args = args?;
            let access =
                ToolResourceAccess::shared(ToolResource::response_store(&args.response_id));
            // It touches no network, but a channel has it only with the web.
            let capability = match self.audience {
                Audience::Owner => None,
                Audience::Channel => Some(CapabilityRequest::network(
                    NetworkTarget::ToolManaged,
                    CapabilitySource::built_in_tool("get_search_content"),
                )),
            };
            Ok(PreparedToolInvocation::resource_aware(
                [access],
                capability,
                metadata(),
                move |_context| Box::pin(async move { self.execute(args) }),
            ))
        })
    }
}

fn parse_args(arguments: serde_json::Value) -> Result<GetSearchContentArgs, ToolError> {
    let args: GetSearchContentArgs = serde_json::from_value(arguments)
        .map_err(|error| ToolError::new(ToolErrorKind::InvalidArguments, error.to_string()))?;
    super::storage::validate_response_id(&args.response_id)
        .map_err(|error| ToolError::new(ToolErrorKind::InvalidArguments, error.to_string()))?;
    Ok(args)
}

fn metadata() -> ToolMetadata {
    ToolMetadata::new().operation(OperationKind::Read)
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
