//! Decoding and running `rho/instructions/*`, `rho/model_prompts/*` and
//! `rho/prompt_templates/*` calls for [`crate::Service`]. Kept apart from [`crate::server_calls`] so
//! the global files' methods sit behind one
//! [`crate::server_calls::ServiceCall`] variant.

use serde_json::Value;

use crate::methods::*;
use crate::{
    server::Service,
    server_calls::{answer, Answer},
    server_codec::decode_params,
    ErrorCode, RpcError,
};

/// A `rho/instructions/*`, `rho/model_prompts/*` or `rho/prompt_templates/*`
/// request whose params decoded.
pub(crate) enum GlobalFilesCall {
    ReadInstructions(InstructionsFileGetParams),
    WriteInstructions(InstructionsFileSetParams),
    ListModelPrompts(ModelPromptsListParams),
    WriteModelPrompt(ModelPromptsFileSetParams),
    DeleteModelPrompt(ModelPromptsFileDeleteParams),
    ListTemplates(PromptTemplatesListParams),
    WriteTemplate(PromptTemplatesFileSetParams),
    DeleteTemplate(PromptTemplatesFileDeleteParams),
}

impl GlobalFilesCall {
    /// What the global instructions' methods' names start with.
    pub(crate) const INSTRUCTIONS: &str = "rho/instructions/";
    /// What the per-model prompts' methods' names start with.
    pub(crate) const MODEL_PROMPTS: &str = "rho/model_prompts/";
    /// What the prompt templates' methods' names start with.
    pub(crate) const PROMPT_TEMPLATES: &str = "rho/prompt_templates/";

    /// Whether `method` is named under one of the prefixes.
    pub(crate) fn handles(method: &str) -> bool {
        [
            Self::INSTRUCTIONS,
            Self::MODEL_PROMPTS,
            Self::PROMPT_TEMPLATES,
        ]
        .iter()
        .any(|prefix| method.starts_with(prefix))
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
            MODEL_PROMPTS_LIST => {
                decode_params::<ModelPromptsList>(params).map(Self::ListModelPrompts)
            }
            MODEL_PROMPTS_FILE_SET => {
                decode_params::<ModelPromptsFileSet>(params).map(Self::WriteModelPrompt)
            }
            MODEL_PROMPTS_FILE_DELETE => {
                decode_params::<ModelPromptsFileDelete>(params).map(Self::DeleteModelPrompt)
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

    /// The [`Answer`] to the call.
    pub(crate) fn run<Svc: Service>(self, service: &Svc) -> Answer<'_> {
        match self {
            Self::ReadInstructions(params) => {
                answer::<InstructionsFileGet, _>(|| service.read_instructions_file(params))
            }
            Self::WriteInstructions(params) => {
                answer::<InstructionsFileSet, _>(|| service.write_instructions_file(params))
            }
            Self::ListModelPrompts(params) => {
                answer::<ModelPromptsList, _>(|| service.list_model_prompts(params))
            }
            Self::WriteModelPrompt(params) => {
                answer::<ModelPromptsFileSet, _>(|| service.write_model_prompt_file(params))
            }
            Self::DeleteModelPrompt(params) => {
                answer::<ModelPromptsFileDelete, _>(|| service.delete_model_prompt_file(params))
            }
            Self::ListTemplates(params) => {
                answer::<PromptTemplatesList, _>(|| service.list_prompt_templates(params))
            }
            Self::WriteTemplate(params) => {
                answer::<PromptTemplatesFileSet, _>(|| service.write_prompt_template_file(params))
            }
            Self::DeleteTemplate(params) => answer::<PromptTemplatesFileDelete, _>(|| {
                service.delete_prompt_template_file(params)
            }),
        }
    }
}
