//! `rho/prompt_templates/*`: the user's global prompt templates, listed as
//! a session finds them ([`Definitions`]), and their files added, edited,
//! renamed and deleted.
//!
//! One lock covers the folder, since a write also depends on the names of
//! the other files. It is beside the folder, not in it.

use std::{
    fs, io,
    path::{Component, Path},
};

use rho_protocol::{
    ConfigRevision, ErrorCode, PromptTemplate, PromptTemplateOverride, PromptTemplateSource,
    PromptTemplateStatus, PromptTemplatesFileDeleteParams, PromptTemplatesFileDeleteResponse,
    PromptTemplatesFileSetParams, PromptTemplatesFileSetResponse, PromptTemplatesListResponse,
    RpcError,
};

use super::super::text_file;
use crate::{
    config_writer::{
        self,
        edit_lock::{acquire_edit_lock, EditFileLock},
    },
    prompt_templates::{
        file_template_name, validate_entry, Contents, Definition, Definitions, Origin,
        PromptTemplates, Standing,
    },
};

/// Answers `rho/prompt_templates/list` for a session in `workspace`, or in
/// no project, with the templates `configured` in `config.toml`.
pub(super) fn list(
    home: &Path,
    workspace: Option<&Path>,
    configured: PromptTemplates,
) -> Result<PromptTemplatesListResponse, RpcError> {
    let folder = crate::paths::user_prompts_dir(home);
    let found = Definitions::find(workspace, Some(home), configured);
    if let Some(error) = &found.unread {
        return Err(unreadable(&folder, error));
    }
    let templates = found
        .iter()
        .filter_map(|(definition, standing)| listed(definition, standing))
        .collect();
    Ok(PromptTemplatesListResponse::new(
        crate::paths::without_verbatim_prefix(folder),
        templates,
    ))
}

/// `definition` as the list shows it; `None` for a project's.
fn listed(definition: &Definition, standing: Standing<'_>) -> Option<PromptTemplate> {
    let (text, bytes) = match &definition.contents {
        Contents::Text(text) => (Some(text.clone()), Some(text.as_bytes())),
        Contents::NotUtf8(bytes) => (None, Some(bytes.as_slice())),
        Contents::Unreadable(_) => (None, None),
    };
    let source = match &definition.origin {
        Origin::Global(path) => PromptTemplateSource::File {
            file: file_name(path),
            path: crate::paths::without_verbatim_prefix(path.clone()),
            revision: text_file::revision(bytes),
        },
        Origin::Config => PromptTemplateSource::Config,
        Origin::Project(_) => return None,
    };
    let status = match standing {
        Standing::Used => PromptTemplateStatus::Used,
        Standing::Skipped(message) => PromptTemplateStatus::Skipped {
            message: message.to_owned(),
        },
        Standing::Overridden(winner) => PromptTemplateStatus::Overridden {
            by: match &winner.origin {
                Origin::Config => PromptTemplateOverride::Config,
                Origin::Project(path) => PromptTemplateOverride::Project {
                    path: crate::paths::without_verbatim_prefix(path.clone()),
                },
                Origin::Global(path) => PromptTemplateOverride::File {
                    file: file_name(path),
                },
            },
        },
    };
    Some(PromptTemplate::new(
        definition.name.clone(),
        text,
        source,
        status,
    ))
}

/// The file name of a template file, which [`file_template_name`] found to
/// be Unicode.
fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// Answers `rho/prompt_templates/file/set`.
pub(super) fn set(
    home: &Path,
    params: PromptTemplatesFileSetParams,
) -> Result<PromptTemplatesFileSetResponse, RpcError> {
    validate_entry(&params.name, &params.text).map_err(|error| invalid(error.to_string()))?;
    let replaces = params
        .replaces
        .map(|replaces| Ok::<_, RpcError>((FileName::parse(replaces.file)?, replaces.revision)))
        .transpose()?;
    let folder = crate::paths::user_prompts_dir(home);
    let _locked = lock(&folder)?;
    let text = params.text.as_bytes();
    let file = match replaces {
        None => {
            let file = FileName::of(&params.name, "md");
            refuse_taken(&folder, &params.name, None)?;
            let path = folder.join(&file.0);
            text_file::create(&path, text)
                .map_err(|error| not_written(&path, &params.name, &path, &error))?;
            file
        }
        Some((file, revision)) => {
            let current = current(&folder, &file, &revision)?;
            let edited = file.renamed(&params.name);
            if edited != file {
                refuse_taken(&folder, &params.name, Some(&file))?;
            }
            let text = (current.as_deref() != Some(text)).then_some(text);
            let (from, to) = (folder.join(&file.0), folder.join(&edited.0));
            change(&from, &to, text).map_err(|error| {
                if from == to {
                    text_file::not_written(&from, &error)
                } else {
                    not_written(&from, &params.name, &to, &error)
                }
            })?;
            edited
        }
    };
    Ok(PromptTemplatesFileSetResponse::new(
        file.0,
        text_file::revision(Some(text)),
    ))
}

/// Answers `rho/prompt_templates/file/delete`.
pub(super) fn delete(
    home: &Path,
    params: PromptTemplatesFileDeleteParams,
) -> Result<PromptTemplatesFileDeleteResponse, RpcError> {
    let file = FileName::parse(params.file)?;
    let folder = crate::paths::user_prompts_dir(home);
    let _locked = lock(&folder)?;
    current(&folder, &file, &params.revision)?;
    let path = folder.join(&file.0);
    text_file::remove(&path).map_err(|error| {
        RpcError::new(
            ErrorCode::InternalError,
            format!("could not delete {}: {error}", path.display()),
        )
    })?;
    Ok(PromptTemplatesFileDeleteResponse::new())
}

/// The name of a template file directly in the folder.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileName(String);

impl FileName {
    /// `file`, which a client sent, refused when it could name anything but
    /// a template file directly in the folder.
    fn parse(file: String) -> Result<Self, RpcError> {
        let path = Path::new(&file);
        let mut components = path.components();
        let plain = matches!(
            (components.next(), components.next()),
            // Unequal when a separator or a `.` was dropped.
            (Some(Component::Normal(name)), None) if name == path.as_os_str()
        );
        // On Windows, `a.md:b.md` is another stream of `a.md`.
        if !plain || (cfg!(windows) && file.contains(':')) {
            return Err(invalid(format!(
                "'{file}' is not the name of a file in the prompts folder"
            )));
        }
        if file_template_name(path).is_none() {
            return Err(invalid(format!(
                "'{file}' is not a prompt template file: its name must end in .md or .txt"
            )));
        }
        Ok(Self(file))
    }

    fn of(name: &str, extension: &str) -> Self {
        Self(format!("{name}.{extension}"))
    }

    /// This file's name once it makes template `name`.
    fn renamed(&self, name: &str) -> Self {
        // `parse` found one of the two extensions.
        Self::of(
            name,
            if self.0.ends_with(".txt") {
                "txt"
            } else {
                "md"
            },
        )
    }
}

fn invalid(message: String) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, message)
}

/// Takes the folder's lock, beside it.
fn lock(folder: &Path) -> Result<EditFileLock, RpcError> {
    acquire_edit_lock(folder).map_err(|error| text_file::not_locked(folder, &error))
}

/// What `file` holds, while it is there and still at `expected`; `None` for
/// a link that leads nowhere, which has an absent file's revision.
fn current(
    folder: &Path,
    file: &FileName,
    expected: &ConfigRevision,
) -> Result<Option<Vec<u8>>, RpcError> {
    let path = folder.join(&file.0);
    let bytes = text_file::read(&path)?;
    let there = bytes.is_some() || path.is_symlink();
    if !there || text_file::revision(bytes.as_deref()) != *expected {
        return Err(text_file::changed(&path));
    }
    Ok(bytes)
}

/// Refuses `name` when an entry of the folder other than `except` has it,
/// ignoring case, whether or not rho can use that one.
fn refuse_taken(folder: &Path, name: &str, except: Option<&FileName>) -> Result<(), RpcError> {
    let taken = entry_names(folder)?.into_iter().find(|entry| {
        file_template_name(Path::new(entry)).is_some_and(|other| other.eq_ignore_ascii_case(name))
            && except.is_none_or(|except| except.0 != *entry)
    });
    match taken {
        Some(entry) => Err(taken_by(name, &folder.join(entry))),
        None => Ok(()),
    }
}

fn taken_by(name: &str, path: &Path) -> RpcError {
    invalid(format!(
        "prompt template '{name}' already exists, in {}",
        path.display()
    ))
}

/// The template file at `path` did not become template `name` at `to`. An
/// entry [`refuse_taken`] let through can still hold that path: `a.MD`
/// makes no template, but is `a.md` where case is ignored.
fn not_written(path: &Path, name: &str, to: &Path, error: &io::Error) -> RpcError {
    // Creating the folder fails so too, where a link that leads nowhere is.
    if error.kind() == io::ErrorKind::AlreadyExists && to.symlink_metadata().is_ok() {
        taken_by(name, to)
    } else {
        text_file::not_written(path, error)
    }
}

/// The Unicode names of the folder's entries; none when there is no folder.
fn entry_names(folder: &Path) -> Result<Vec<String>, RpcError> {
    let read = || {
        fs::read_dir(folder)?
            .map(|entry| Ok(entry?.file_name().into_string().ok()))
            .filter_map(Result::transpose)
            .collect::<io::Result<_>>()
    };
    match read() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        names => names.map_err(|error| unreadable(folder, &error)),
    }
}

fn unreadable(folder: &Path, error: &io::Error) -> RpcError {
    RpcError::new(
        ErrorCode::InternalError,
        format!("could not read {}: {error}", folder.display()),
    )
}

/// Renames the template file at `from` to `to` when they differ, a link and
/// not its target, and writes `text` to it, if any. A failure leaves the
/// file at `from` as it was, or says where it is now. A daemon that stops
/// halfway leaves the old text under one of the names, or under the third
/// one [`rename_case`] may use.
fn change(from: &Path, to: &Path, text: Option<&[u8]>) -> io::Result<()> {
    let leads_somewhere = from.exists();
    let write = if leads_somewhere {
        text_file::replace
    } else {
        // A link whose target is missing, which this creates.
        text_file::create
    };
    if from == to {
        return text.map_or(Ok(()), |text| write(from, text));
    }
    text_file::ensure_removable(from)?;
    if text.is_some() && leads_somewhere {
        config_writer::ensure_writable(from)?;
    }
    rename(from, to)?;
    let Some(text) = text else {
        return Ok(());
    };
    write(to, text).map_err(|error| {
        let undone = if differ_only_in_case(from, to) {
            rename_case(to, from)
        } else {
            fs::rename(to, from)
        };
        match undone {
            Ok(()) => error,
            Err(undo) => stranded(&error, to, &undo),
        }
    })
}

/// `error`, saying that the file is now at `path`, since `undo` kept it from
/// its old name.
fn stranded(error: &io::Error, path: &Path, undo: &io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!(
            "{error}; it is now {} with its old text, since renaming it back failed: {undo}",
            path.display()
        ),
    )
}

/// Renames `from` to `to` without ever replacing another file.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    // An empty file takes the name first, and only it is replaced. A daemon
    // that stops in between leaves it, listed as skipped, to be deleted.
    match fs::File::create_new(to) {
        Ok(placeholder) => {
            // Windows may refuse to replace an open file.
            drop(placeholder);
            fs::rename(from, to).inspect_err(|_| {
                let _ = fs::remove_file(to);
            })
        }
        // Only the case differs, on a file system that ignores it, so the
        // file in the way is `from`: `refuse_taken` found no other.
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists && differ_only_in_case(from, to) =>
        {
            rename_case(from, to)
        }
        Err(error) => Err(error),
    }
}

/// Renames `from` to `to`, which name one file on a file system that ignores
/// case. Linux reports success there and changes nothing, so the file then
/// goes through a third name.
fn rename_case(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)?;
    let listed = fs::read_dir(to.with_file_name(""))?
        .filter_map(Result::ok)
        .any(|entry| Some(entry.file_name().as_os_str()) == to.file_name());
    if listed {
        return Ok(());
    }
    let aside = to.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    fs::rename(from, &aside)?;
    fs::rename(&aside, to).map_err(|error| match fs::rename(&aside, from) {
        Ok(()) => error,
        Err(undo) => stranded(&error, &aside, &undo),
    })
}

fn differ_only_in_case(a: &Path, b: &Path) -> bool {
    matches!((a.file_name(), b.file_name()), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b))
}
