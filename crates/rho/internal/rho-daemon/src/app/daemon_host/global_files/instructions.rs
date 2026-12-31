//! `rho/instructions/file/*`: the user's global instructions, read and
//! replaced whole under the lock `/remember global` appends to them under.

use std::path::Path;

use rho_protocol::{
    InstructionsFileGetResponse, InstructionsFileSetParams, InstructionsFileSetResponse, RpcError,
};

use super::super::text_file;
use rho_sessions::prompt::agents_md::lock_instructions;

/// Answers `rho/instructions/file/get`.
pub(super) fn get(home: &Path) -> Result<InstructionsFileGetResponse, RpcError> {
    let path = rho_sessions::paths::user_agents_md(home);
    let bytes = text_file::read(&path)?;
    let text = bytes
        .as_deref()
        .map(|bytes| text_file::utf8(&path, bytes))
        .transpose()?
        .map(str::to_owned);
    Ok(InstructionsFileGetResponse::new(
        rho_other_agents::paths::without_verbatim_prefix(path),
        text_file::revision(bytes.as_deref()),
        text,
    ))
}

/// Answers `rho/instructions/file/set`: writes the text, or deletes the file
/// when there is none, while the file is still at the params' revision.
pub(super) fn set(
    home: &Path,
    lock_dir: &Path,
    params: InstructionsFileSetParams,
) -> Result<InstructionsFileSetResponse, RpcError> {
    let path = rho_sessions::paths::user_agents_md(home);
    let _locks =
        lock_instructions(&path, lock_dir).map_err(|error| text_file::not_locked(&path, &error))?;
    let current = text_file::read(&path)?;
    if text_file::revision(current.as_deref()) != params.revision {
        return Err(text_file::changed(&path));
    }
    let text = params.text.as_deref().map(str::as_bytes);
    match (&current, text) {
        (_, Some(text)) => text_file::save(&path, current.as_deref(), text)?,
        (Some(current), None) => text_file::remove(&path, Some(current))?,
        (None, None) => {}
    }
    Ok(InstructionsFileSetResponse::new(text_file::revision(text)))
}
