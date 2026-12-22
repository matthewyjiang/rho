//! `rho/model_prompts/*`: the user's per-model prompts, listed by the rule
//! sessions follow ([`ModelPromptCatalog::problem_with`]), and their files
//! added, edited and deleted.
//!
//! One lock covers the folder, since a write also depends on which models
//! the other files name: the one `rho model-prompt edit` takes.

use std::{
    fs,
    path::{Path, PathBuf},
};

use rho_protocol::{
    ErrorCode, ModelPrompt, ModelPromptMode as WireMode, ModelPromptStatus,
    ModelPromptsFileDeleteParams, ModelPromptsFileDeleteResponse, ModelPromptsFileSetParams,
    ModelPromptsFileSetResponse, ModelPromptsListResponse, RpcError,
};
use serde::Deserialize;

use super::super::text_file;
use crate::{
    config_writer::edit_lock::EditFileLock,
    frontmatter,
    prompt::{
        model_prompt_edit::{available_path, compose, lock_catalog},
        model_prompts::{
            directory, ModelPromptCatalog, ModelPromptFile, ModelPromptMode, ModelPromptProblem,
            NamedModel,
        },
    },
};

/// Answers `rho/model_prompts/list`.
pub(super) fn list(home: &Path) -> Result<ModelPromptsListResponse, RpcError> {
    let catalog = read(home)?;
    let prompts = catalog
        .files
        .iter()
        .map(|file| listed(&catalog, file))
        .collect();
    Ok(ModelPromptsListResponse::new(
        crate::paths::without_verbatim_prefix(directory(home)),
        prompts,
    ))
}

/// `file` as the list shows it.
fn listed(catalog: &ModelPromptCatalog, file: &ModelPromptFile) -> ModelPrompt {
    let status = match catalog.problem_with(file) {
        None => ModelPromptStatus::Used,
        Some(problem) => ModelPromptStatus::Invalid {
            message: match problem {
                // The entry has the file's path beside it.
                ModelPromptProblem::Broken { reason, .. } => reason,
                ModelPromptProblem::Duplicate { .. } => problem.to_string(),
            },
        },
    };
    let mut prompt = ModelPrompt::new(
        text_file::name(&file.path),
        shown(&file.path),
        text_file::revision(file.bytes.as_deref()),
        status,
    );
    if let Some(NamedModel { provider, model }) = file.names.clone() {
        prompt.provider = Some(provider);
        prompt.model = Some(model);
    }
    if let Some(source) = source(file.bytes.as_deref()) {
        let split = frontmatter::split(source).ok();
        prompt.mode = split.and_then(|split| mode(split.yaml));
        prompt.text = Some(split.map_or(source, |split| split.body).to_owned());
    }
    prompt
}

/// The mode `yaml` says, whatever else is wrong with it.
fn mode(yaml: &str) -> Option<WireMode> {
    #[derive(Deserialize)]
    struct Mode {
        #[serde(default)]
        mode: ModelPromptMode,
    }
    let Mode { mode } = serde_yaml_ng::from_str(yaml).ok()?;
    Some(match mode {
        ModelPromptMode::Append => WireMode::Append,
        ModelPromptMode::Replace => WireMode::Replace,
    })
}

fn source(bytes: Option<&[u8]>) -> Option<&str> {
    std::str::from_utf8(bytes?).ok()
}

/// `path` for showing. JSON holds no name that isn't Unicode, and one such
/// file must not cost the client the list; no write can name it.
fn shown(path: &Path) -> PathBuf {
    let path = crate::paths::without_verbatim_prefix(path.to_owned());
    match path.to_str() {
        Some(_) => path,
        None => path.to_string_lossy().into_owned().into(),
    }
}

/// Answers `rho/model_prompts/file/set`.
pub(super) fn set(
    home: &Path,
    params: ModelPromptsFileSetParams,
) -> Result<ModelPromptsFileSetResponse, RpcError> {
    let mode = match params.mode {
        WireMode::Append => ModelPromptMode::Append,
        WireMode::Replace => ModelPromptMode::Replace,
        _ => return Err(invalid("the mode must be append or replace".to_owned())),
    };
    let target = NamedModel {
        provider: params.provider,
        model: params.model,
    };
    let compose = |original| {
        compose(&target, mode, &params.text, original)
            .map_err(|error| invalid(format!("{error:#}")))
    };
    let folder = directory(home);
    let replaces = match params.replaces {
        Some(replaces) => Some((path_of(&folder, &replaces.file)?, replaces.revision)),
        None => {
            // Before the lock, which creates the folder.
            compose(None)?;
            None
        }
    };
    let _locked = lock(&folder)?;
    let catalog = read(home)?;
    let (path, current) = match replaces {
        None => (available_path(&folder, &target).map_err(internal)?, None),
        Some((path, revision)) => {
            let current = text_file::current(&path, &revision)?;
            let edited = catalog
                .files
                .iter()
                .find(|file| file.path == path && file.bytes == current)
                .ok_or_else(|| text_file::changed(&path))?;
            refuse_renaming(&catalog, edited, &target)?;
            (path, current)
        }
    };
    refuse_taken(&catalog, &target, &path)?;
    refuse_shared(&catalog, &folder, &path)?;
    let contents = compose(source(current.as_deref()))?;
    let written = match &current {
        Some(current) if current == contents.as_bytes() => Ok(()),
        Some(_) => text_file::replace(&path, contents.as_bytes()),
        // A new file, or a link whose target is missing, which this creates.
        None => text_file::create(&path, contents.as_bytes()),
    };
    written.map_err(|error| text_file::not_written(&path, &error))?;
    Ok(ModelPromptsFileSetResponse::new(
        text_file::name(&path),
        text_file::revision(Some(contents.as_bytes())),
    ))
}

/// Answers `rho/model_prompts/file/delete`.
pub(super) fn delete(
    home: &Path,
    params: ModelPromptsFileDeleteParams,
) -> Result<ModelPromptsFileDeleteResponse, RpcError> {
    let folder = directory(home);
    let path = path_of(&folder, &params.file)?;
    let _locked = lock(&folder)?;
    text_file::current(&path, &params.revision)?;
    text_file::remove(&path).map_err(|error| text_file::not_deleted(&path, &error))?;
    Ok(ModelPromptsFileDeleteResponse::new())
}

/// Refuses to give `edited` to another model than `target` while its own
/// model's sessions use it.
fn refuse_renaming(
    catalog: &ModelPromptCatalog,
    edited: &ModelPromptFile,
    target: &NamedModel,
) -> Result<(), RpcError> {
    match (catalog.problem_with(edited), &edited.names) {
        (None, Some(names)) if names != target => Err(invalid(format!(
            "{} is the prompt of {}/{}; add another file for {}/{}",
            edited.path.display(),
            names.provider,
            names.model,
            target.provider,
            target.model
        ))),
        _ => Ok(()),
    }
}

/// Refuses `target` when a file other than the one at `path` names it, valid
/// or not: with two, none of its sessions would start.
fn refuse_taken(
    catalog: &ModelPromptCatalog,
    target: &NamedModel,
    path: &Path,
) -> Result<(), RpcError> {
    let taken = catalog
        .files
        .iter()
        .find(|file| file.names.as_ref() == Some(target) && file.path != path);
    match taken {
        Some(file) => Err(invalid(format!(
            "{}/{} already has a prompt, in {}",
            target.provider,
            target.model,
            file.path.display()
        ))),
        None => Ok(()),
    }
}

/// Refuses to write `path` when the write, which goes through links, would
/// also change or make another file of the folder: both would then name the
/// model.
fn refuse_shared(catalog: &ModelPromptCatalog, folder: &Path, path: &Path) -> Result<(), RpcError> {
    let written = destination(path);
    let shared = catalog
        .files
        .iter()
        .map(|file| &file.path)
        .find(|other| *other != path && destination(other) == written);
    // A link's missing target is no file of the catalog yet.
    let made = path.is_symlink()
        && written
            .extension()
            .is_some_and(|extension| extension == "md")
        && folder.canonicalize().ok().as_deref() == written.parent();
    let other = match shared {
        Some(other) => other,
        None if made => &written,
        None => return Ok(()),
    };
    Err(invalid(format!(
        "{} and {} are one file through a link, so both would name the model; delete the link first",
        path.display(),
        other.display()
    )))
}

/// The file `path` leads to, there or missing, spelled one way for every
/// link to it.
fn destination(path: &Path) -> PathBuf {
    /// As many links as Linux follows; a longer chain leads nowhere.
    const MAX_LINKS: usize = 40;
    if let Ok(reached) = path.canonicalize() {
        return reached;
    }
    let mut reached = path.to_owned();
    for _ in 0..MAX_LINKS {
        let Ok(next) = fs::read_link(&reached) else {
            break;
        };
        reached = reached.with_file_name("").join(next);
    }
    let folder = reached
        .parent()
        .and_then(|parent| parent.canonicalize().ok());
    match (folder, reached.file_name()) {
        (Some(folder), Some(name)) => folder.join(name),
        _ => reached,
    }
}

/// The path of `file`, which a client sent, refused when it could name
/// anything but a prompt file directly in the folder.
fn path_of(folder: &Path, file: &str) -> Result<PathBuf, RpcError> {
    if !text_file::is_plain_name(file) {
        return Err(invalid(format!(
            "'{file}' is not the name of a file in the model prompts folder"
        )));
    }
    if Path::new(file)
        .extension()
        .is_none_or(|extension| extension != "md")
    {
        return Err(invalid(format!(
            "'{file}' is not a model prompt file: its name must end in .md"
        )));
    }
    Ok(folder.join(file))
}

fn read(home: &Path) -> Result<ModelPromptCatalog, RpcError> {
    ModelPromptCatalog::read(home).map_err(internal)
}

fn lock(folder: &Path) -> Result<EditFileLock, RpcError> {
    lock_catalog(folder).map_err(|error| text_file::not_locked(folder, &error))
}

fn invalid(message: String) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, message)
}

fn internal(error: anyhow::Error) -> RpcError {
    RpcError::new(ErrorCode::InternalError, format!("{error:#}"))
}

#[cfg(test)]
#[path = "model_prompts_tests.rs"]
mod tests;
