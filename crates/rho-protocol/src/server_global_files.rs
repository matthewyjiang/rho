//! Decoding and running `rho/instructions/*` and `rho/prompt_templates/*`
//! calls for [`crate::Service`]. Kept apart from [`crate::server_calls`] so
//! the global files' methods sit behind one
//! [`crate::server_calls::ServiceCall`] variant.

use serde_json::Value;

use crate::methods::*;
use crate::{
    server::Service,
    server_codec::{decode_params, encode_result},
    ErrorCode, RpcError,
};

/// A `rho/instructions/*` or `rho/prompt_templates/*` request whose params
/// decoded.
pub(crate) enum GlobalFilesCall {
    ReadInstructions(InstructionsFileGetParams),
    WriteInstructions(InstructionsFileSetParams),
    ListTemplates(PromptTemplatesListParams),
    WriteTemplate(PromptTemplatesFileSetParams),
    DeleteTemplate(PromptTemplatesFileDeleteParams),
}

impl GlobalFilesCall {
    /// What the global instructions' methods' names start with.
    pub(crate) const INSTRUCTIONS: &str = "rho/instructions/";
    /// What the prompt templates' methods' names start with.
    pub(crate) const PROMPT_TEMPLATES: &str = "rho/prompt_templates/";

    /// Whether `method` is named under one of the prefixes.
    pub(crate) fn handles(method: &str) -> bool {
        method.starts_with(Self::INSTRUCTIONS) || method.starts_with(Self::PROMPT_TEMPLATES)
    }

    /// Decodes a request for a method [`Self::handles`] accepts, or refuses
    /// one the protocol does not define.
    pub(crate) fn decode(method: &str, params: Option<Value>) -> Result<Self, RpcError> {
        match method {
            INSTRUCTIONS_FILE_GET => {
                decode_params::<InstructionsFileGet>(params).map(Self::ReadInstructions)
            }
            INSTRUCTIONS_FILE_SET => {
                decode_params::<InstructionsFileSet>(params).map(Self::WriteInstructions)
            }
            PROMPT_TEMPLATES_LIST => {
                decode_params::<PromptTemplatesList>(params).map(Self::ListTemplates)
            }
            PROMPT_TEMPLATES_FILE_SET => {
                decode_params::<PromptTemplatesFileSet>(params).map(Self::WriteTemplate)
            }
            PROMPT_TEMPLATES_FILE_DELETE => {
                decode_params::<PromptTemplatesFileDelete>(params).map(Self::DeleteTemplate)
            }
            method => Err(RpcError::new(
                ErrorCode::MethodNotFound,
                format!("unknown method {method}"),
            )),
        }
    }

    /// Runs the call, returning its answer.
    pub(crate) async fn run<Svc: Service>(self, service: &Svc) -> Result<Value, RpcError> {
        match self {
            Self::ReadInstructions(params) => {
                encode_result::<InstructionsFileGet>(&service.read_instructions_file(params).await?)
            }
            Self::WriteInstructions(params) => encode_result::<InstructionsFileSet>(
                &service.write_instructions_file(params).await?,
            ),
            Self::ListTemplates(params) => {
                encode_result::<PromptTemplatesList>(&service.list_prompt_templates(params).await?)
            }
            Self::WriteTemplate(params) => encode_result::<PromptTemplatesFileSet>(
                &service.write_prompt_template_file(params).await?,
            ),
            Self::DeleteTemplate(params) => encode_result::<PromptTemplatesFileDelete>(
                &service.delete_prompt_template_file(params).await?,
            ),
        }
    }
}
