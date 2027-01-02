//! `rho/prompt_templates/*`: the user's global prompt templates, listed as
//! a session finds them ([`Definitions`]), and their files added, edited,
//! renamed and deleted.
//!
//! One lock covers the folder, since a write also depends on the names of
//! the other files. It is beside the folder, not in it.

use std::{fs, io, path::Path};

use rho_protocol::{
    PromptTemplate, PromptTemplateOverride, PromptTemplateSource, PromptTemplateStatus,
    PromptTemplatesFileDeleteParams, PromptTemplatesFileDeleteResponse,
    PromptTemplatesFileSetParams, PromptTemplatesFileSetResponse, PromptTemplatesListResponse,
    RpcError,
};
use rho_providers::file_lock::FileLock;

use super::super::text_file::{self, invalid, unreadable};
use rho_atomic_file::{
    link_destination, move_to_free_path, remove_if_unchanged, replace_if_unchanged,
    replace_regular_if_unchanged, ReplacedAccess, Replacement,
};
use rho_sessions::{
    edit_lock::acquire_edit_lock,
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
    let folder = rho_sessions::paths::user_prompts_dir(home);
    let found = Definitions::find(workspace, Some(home), configured);
    if let Some(error) = &found.unread {
        return Err(unreadable(&folder, error));
    }
    let templates = found
        .iter()
        .filter_map(|(definition, standing)| listed(definition, standing))
        .collect();
    Ok(PromptTemplatesListResponse::new(
        rho_other_agents::paths::without_verbatim_prefix(folder),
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
            file: text_file::name(path),
            path: rho_other_agents::paths::without_verbatim_prefix(path.clone()),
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
                    path: rho_other_agents::paths::without_verbatim_prefix(path.clone()),
                },
                Origin::Global(path) => PromptTemplateOverride::File {
                    file: text_file::name(path),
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

/// Answers `rho/prompt_templates/file/set`.
pub(super) fn set(
    home: &Path,
    params: PromptTemplatesFileSetParams,
) -> Result<PromptTemplatesFileSetResponse, RpcError> {
    validate_entry(&params.name, &params.text).map_err(invalid)?;
    let replaces = params
        .replaces
        .map(|replaces| Ok::<_, RpcError>((FileName::parse(replaces.file)?, replaces.revision)))
        .transpose()?;
    let folder = rho_sessions::paths::user_prompts_dir(home);
    let _locked = lock(&folder)?;
    let text = params.text.as_bytes();
    let file = match replaces {
        None => {
            let file = FileName::of(&params.name, "md");
            refuse_taken(&folder, &params.name, None)?;
            let path = folder.join(&file.0);
            match replace_regular_if_unchanged(
                &path,
                /*expected*/ None,
                text,
                ReplacedAccess::KeptOrUmask,
            ) {
                // `a.MD` makes no template, so [`refuse_taken`] let it
                // through, but it is `a.md` where case is ignored.
                Ok(Replacement::Changed) => return Err(taken_by(&params.name, &path)),
                replaced => text_file::saved(&path, replaced)?,
            }
            file
        }
        Some((file, revision)) => {
            let current = text_file::current(&folder.join(&file.0), &revision)?;
            let edited = file.renamed(&params.name);
            if edited != file {
                refuse_taken(&folder, &params.name, Some(&file))?;
            }
            let text = (current.as_deref() != Some(text)).then_some(text);
            let (from, to) = (folder.join(&file.0), folder.join(&edited.0));
            if from != to {
                save_and_rename(&from, &to, &params.name, current.as_deref(), text)?;
            } else if let Some(text) = text {
                text_file::save(&from, current.as_deref(), text)?;
            }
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
    let folder = rho_sessions::paths::user_prompts_dir(home);
    let _locked = lock(&folder)?;
    let path = folder.join(&file.0);
    text_file::delete(&path, &params.revision)?;
    Ok(PromptTemplatesFileDeleteResponse::new())
}

/// The name of a template file directly in the folder.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileName(String);

impl FileName {
    /// `file`, which a client sent, refused when it could name anything but
    /// a template file directly in the folder.
    fn parse(file: String) -> Result<Self, RpcError> {
        if !text_file::is_plain_name(&file) {
            return Err(invalid(format!(
                "'{file}' is not the name of a file in the prompts folder"
            )));
        }
        if file_template_name(Path::new(&file)).is_none() {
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

/// Takes the folder's lock, beside it.
fn lock(folder: &Path) -> Result<FileLock, RpcError> {
    acquire_edit_lock(folder).map_err(|error| text_file::not_locked(folder, &error))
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
fn not_renamed(path: &Path, name: &str, to: &Path, error: &io::Error) -> RpcError {
    if error.kind() == io::ErrorKind::AlreadyExists {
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

/// Writes `text`, if any, to the template file at `from`, which held `read`,
/// and renames it to `to`, a link and not its target. A failure leaves the
/// file as it was, or says what it holds. A daemon that stops halfway leaves
/// the new text under the old name, or under the third one [`rename_case`]
/// may use.
fn save_and_rename(
    from: &Path,
    to: &Path,
    name: &str,
    read: Option<&[u8]>,
    text: Option<&[u8]>,
) -> Result<(), RpcError> {
    text_file::ensure_removable(from).map_err(|error| text_file::not_written(from, error))?;
    if let Some(text) = text {
        text_file::save(from, read, text)?;
    }
    rename(from, to).map_err(|error| {
        let mut failed = not_renamed(from, name, to, &error);
        let undone = match (text, read) {
            (None, _) => Ok(Replacement::Done),
            (Some(text), Some(read)) => {
                replace_if_unchanged(from, Some(text), read, ReplacedAccess::KeptOrUmask)
            }
            // The link led nowhere, so its target is new.
            (Some(text), None) => remove_if_unchanged(&link_destination(from), Some(text)),
        };
        // Someone's edit since then stays.
        if let Err(undo) = undone {
            failed.message = format!(
                "{}; {} has the new text, since undoing that failed: {undo}",
                failed.message,
                from.display()
            );
        }
        failed
    })
}

/// Renames `from` to `to` without ever replacing another file.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let is_taken = |error: &io::Error| error.kind() == io::ErrorKind::AlreadyExists;
    let renamed = match move_to_free_path(from, to) {
        Err(error) if !is_taken(&error) => rename_over_own(from, to),
        renamed => renamed,
    };
    match renamed {
        // Only the case differs, on a file system that ignores it, so the
        // file in the way is `from`. The folder lists none of the new name
        // then, but does where an editor has just saved one.
        Err(error)
            if is_taken(&error)
                && differ_only_in_case(from, to)
                && !is_listed(to).unwrap_or(true) =>
        {
            rename_case(from, to)
        }
        renamed => renamed,
    }
}

/// [`rename`] on a file system that cannot refuse to replace a file. An empty
/// file takes the name first, and only it is replaced. A daemon that stops in
/// between leaves it, listed as skipped, to be deleted.
fn rename_over_own(from: &Path, to: &Path) -> io::Result<()> {
    // Windows may refuse to replace an open file.
    drop(fs::File::create_new(to)?);
    fs::rename(from, to).inspect_err(|_| {
        let _ = fs::remove_file(to);
    })
}

/// Renames `from` to `to`, which name one file on a file system that ignores
/// case. Linux reports success there and changes nothing, so the file then
/// goes through a third name.
fn rename_case(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)?;
    if is_listed(to)? {
        return Ok(());
    }
    let aside = to.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    fs::rename(from, &aside)?;
    fs::rename(&aside, to).map_err(|error| match fs::rename(&aside, from) {
        Ok(()) => error,
        Err(undo) => io::Error::new(
            error.kind(),
            format!(
                "{error}; it is now {}, since renaming it back failed: {undo}",
                aside.display()
            ),
        ),
    })
}

/// Whether the folder of `path` has an entry of just its name, case included.
fn is_listed(path: &Path) -> io::Result<bool> {
    Ok(fs::read_dir(path.with_file_name(""))?
        .filter_map(Result::ok)
        .any(|entry| Some(entry.file_name().as_os_str()) == path.file_name()))
}

fn differ_only_in_case(a: &Path, b: &Path) -> bool {
    matches!((a.file_name(), b.file_name()), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b))
}
