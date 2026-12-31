//! `rho/agents/file/*`: an agent's definition file read as text, and the
//! user's own agent files replaced or deleted as `/agents` does it, through
//! the agent module's [`UserAgentFile`], which the TUI's delete uses too.
//!
//! A file's revision is the SHA-256 of its text, so it changes with any
//! byte. A write or delete holds the file's edit lock from the revision
//! check through the change, as the TUI editor's save does, then tells
//! every loaded session that delegates, as the TUI tells its own.

use std::sync::Arc;

use rho_protocol::{
    AgentsFileDeleteParams, AgentsFileDeleteResponse, AgentsFileGetParams, AgentsFileGetResponse,
    AgentsFileSetParams, AgentsFileSetResponse, ConfigRevision, ErrorCode, RpcError,
};

use super::{
    agents::{blocking, place, wire_origin},
    configured::Place,
    sessions::Sessions,
    text_file,
};
use rho_sessions::agent::{
    builtin_source, AgentFileError, AgentOrigin, SaveDefinitionError, UserAgentFile,
};

/// Answers `rho/agents/file/get`.
pub(super) async fn get(params: AgentsFileGetParams) -> Result<AgentsFileGetResponse, RpcError> {
    let place = place(params.workspace.as_deref(), &params.environment)?;
    blocking(move || read(&place, &params.id)).await
}

/// The file of agent `id` found at `place`, or a built-in's embedded text.
fn read(place: &Place, id: &str) -> Result<AgentsFileGetResponse, RpcError> {
    let found = place.agents()?;
    let entry = found.entry(id)?;
    let origin = entry.metadata.origin;
    let (path, text) = match (&entry.metadata.path, origin) {
        (Some(path), _) => {
            // A plugin agent's path is resolved inside its plugin; read it
            // as the catalog did, so a symlink swapped in since fails.
            let text = if origin.is_plugin() {
                rho_workflow::read_resolved_utf8(path).map_err(|error| error.to_string())
            } else {
                std::fs::read_to_string(path).map_err(|error| error.to_string())
            }
            .map_err(|error| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!(
                        "could not read {}: {error}",
                        rho_other_agents::paths::display(path)
                    ),
                )
            })?;
            (
                Some(rho_other_agents::paths::without_verbatim_prefix(
                    path.clone(),
                )),
                text,
            )
        }
        (None, AgentOrigin::BuiltIn) => {
            let text = builtin_source(id).ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InternalError,
                    format!("built-in agent '{id}' has no embedded definition"),
                )
            })?;
            (None, text.to_owned())
        }
        (None, AgentOrigin::Internal) => {
            return Err(RpcError::new(
                ErrorCode::AgentNotEditable,
                format!("agent '{id}' is internal to rho and has no file"),
            ))
        }
        (
            None,
            AgentOrigin::UserPlugin
            | AgentOrigin::ProjectPlugin
            | AgentOrigin::AgentsHome
            | AgentOrigin::RhoHome
            | AgentOrigin::Project
            | AgentOrigin::Workflow,
        ) => {
            return Err(RpcError::new(
                ErrorCode::InternalError,
                format!("agent '{id}' was loaded from no file"),
            ))
        }
    };
    let revision = revision(&text);
    Ok(AgentsFileGetResponse::new(path, text, revision))
}

/// Handles `rho/agents/file/set`.
pub(super) async fn set(
    params: AgentsFileSetParams,
    sessions: &Arc<Sessions>,
) -> Result<AgentsFileSetResponse, RpcError> {
    let place = place(params.workspace.as_deref(), &params.environment)?;
    let response = blocking(move || {
        let file = UserAgentFile::find(&place.agents()?.catalog, &params.id).map_err(file_error)?;
        file.save_text(&params.text, &place.cwd, place.home.as_deref(), |current| {
            revision(current) == params.revision
        })
        .map_err(file_error)?;
        Ok(AgentsFileSetResponse::new(
            rho_other_agents::paths::without_verbatim_prefix(file.path),
            revision(&params.text),
        ))
    })
    .await?;
    sessions.agent_catalog_changed();
    Ok(response)
}

/// Handles `rho/agents/file/delete`.
pub(super) async fn delete(
    params: AgentsFileDeleteParams,
    sessions: &Arc<Sessions>,
) -> Result<AgentsFileDeleteResponse, RpcError> {
    let place = place(params.workspace.as_deref(), &params.environment)?;
    let response = blocking(move || remove(&place, params)).await?;
    sessions.agent_catalog_changed();
    Ok(response)
}

/// Deletes the user's file of `params.id` at `place`, and finds what took
/// over its id.
fn remove(
    place: &Place,
    params: AgentsFileDeleteParams,
) -> Result<AgentsFileDeleteResponse, RpcError> {
    let file = UserAgentFile::find(&place.agents()?.catalog, &params.id).map_err(file_error)?;
    file.delete(&place.cwd, place.home.as_deref(), |current| {
        params
            .revision
            .as_ref()
            .is_none_or(|expected| revision(current) == *expected)
    })
    .map_err(file_error)?;
    // The file is gone whatever this finds; a failed read only leaves the
    // client without the definition that took over.
    let revealed = place.agents().ok().and_then(|found| {
        found
            .catalog
            .find(&params.id)
            .ok()
            .map(|entry| wire_origin(entry.metadata.origin))
    });
    Ok(AgentsFileDeleteResponse::new(
        rho_other_agents::paths::without_verbatim_prefix(file.path),
        revealed,
    ))
}

/// The revision of an agent file holding `text`.
fn revision(text: &str) -> ConfigRevision {
    text_file::revision(Some(text.as_bytes()))
}

/// `error` as the `rho/agents/file/*` error a client tells apart by code.
fn file_error(error: AgentFileError) -> RpcError {
    let code = match &error {
        AgentFileError::NotFound(_) => ErrorCode::AgentNotFound,
        AgentFileError::NotEditable { .. } | AgentFileError::Unsafe(_) => {
            ErrorCode::AgentNotEditable
        }
        AgentFileError::Invalid(_) | AgentFileError::Save(SaveDefinitionError::Validation(_)) => {
            ErrorCode::AgentInvalid
        }
        AgentFileError::Save(SaveDefinitionError::Conflict | SaveDefinitionError::Busy) => {
            ErrorCode::ConfigConflict
        }
        AgentFileError::Save(SaveDefinitionError::Write(_)) => ErrorCode::InternalError,
    };
    RpcError::new(code, error.to_string())
}
