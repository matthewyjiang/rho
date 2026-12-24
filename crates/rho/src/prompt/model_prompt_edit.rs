//! Transactional filesystem work for model prompt editing. Editors run without a catalog lock.

use std::{
    fs,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{bail, Context, Result};
use serde::Serialize;
use tempfile::{NamedTempFile, TempDir};

use super::model_prompts::{self, ModelPromptCatalog, ModelPromptMode, NamedModel};
use crate::config_writer::{
    edit_lock::{acquire_lock_file, EditFileLock},
    ensure_writable, replace_if_unchanged, ReplacedAccess, Replacement,
};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum EditOutcome {
    Saved(PathBuf),
    Unchanged,
}

pub(crate) struct ModelPromptEdit {
    home: PathBuf,
    target: NamedModel,
    existing: Option<PathBuf>,
    original: Vec<u8>,
    draft: TempDir,
    draft_path: PathBuf,
}

impl ModelPromptEdit {
    /// Drafts the one file that names this model, even a broken one, so it can
    /// be repaired, or a new one. Other models' files don't matter.
    pub(crate) fn prepare(home: &Path, provider: &str, model: &str) -> Result<Self> {
        let directory = model_prompts::directory(home);
        fs::create_dir_all(&directory).with_context(|| {
            format!(
                "could not create model prompt directory {}",
                directory.display()
            )
        })?;
        let _lock = lock_for_editor(&directory)?;
        let target = NamedModel {
            provider: provider.to_owned(),
            model: model.to_owned(),
        };
        let (existing, original) = if let Some((path, bytes)) = current_file(home, &target)? {
            ensure_editable(&path)?;
            (Some(path), bytes)
        } else {
            let seed = format!("{}\n", frontmatter(&target, ModelPromptMode::Append, "\n")?);
            // Validate identifiers with the loader, without relaxing its nonempty-body rule.
            model_prompts::parse(Path::new("draft.md"), &format!("{seed}validation"))?;
            (None, seed.into_bytes())
        };
        let draft = tempfile::Builder::new()
            .prefix(".edit-")
            .tempdir_in(&directory)
            .with_context(|| {
                format!("could not create private draft in {}", directory.display())
            })?;
        let draft_path = draft.path().join("draft.md");
        fs::write(&draft_path, &original).context("could not write model prompt draft")?;
        Ok(Self {
            home: home.to_owned(),
            target,
            existing,
            original,
            draft,
            draft_path,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.draft_path
    }

    pub(crate) fn finish(self) -> Result<EditOutcome> {
        match self.commit() {
            Ok(outcome) => Ok(outcome),
            Err(error) => {
                let recovery = self.recover()?;
                Err(error).with_context(|| {
                    format!(
                        "model prompt was not saved; draft preserved at {}",
                        recovery.display()
                    )
                })
            }
        }
    }

    /// Keep the private directory on editor or validation failure, outside the live catalog.
    pub(crate) fn recover(self) -> Result<PathBuf> {
        Ok(self.draft.keep().join("draft.md"))
    }

    fn commit(&self) -> Result<EditOutcome> {
        let bytes = fs::read(self.path()).context("could not read edited model prompt draft")?;
        if bytes == self.original {
            return Ok(EditOutcome::Unchanged);
        }
        let source = std::str::from_utf8(&bytes).context("edited model prompt is not UTF-8")?;
        let (frontmatter, _) = model_prompts::parse(self.path(), source)?;
        let NamedModel { provider, model } = &self.target;
        if frontmatter.provider != *provider || frontmatter.model != *model {
            bail!("edited model prompt must retain provider {provider} and model {model}");
        }
        let directory = model_prompts::directory(&self.home);
        let _lock = lock_for_editor(&directory)?;
        let current = current_file(&self.home, &self.target)?;
        if let Some(path) = &self.existing {
            let changed = || format!("model prompt changed during editing: {}", path.display());
            if current.is_none_or(|(now, _)| now != *path) {
                bail!(changed());
            }
            ensure_editable(path)?;
            // Compares the text too, as it replaces the file.
            let replaced = replace_if_unchanged(
                path,
                Some(&self.original),
                &bytes,
                ReplacedAccess::KeptOrUmask,
            )
            .with_context(|| format!("could not save model prompt {}", path.display()))?;
            return match replaced {
                Replacement::Done => Ok(EditOutcome::Saved(path.clone())),
                Replacement::Changed => bail!(changed()),
            };
        }
        if let Some((path, _)) = current {
            bail!(
                "model prompt was created during editing: {}",
                path.display()
            );
        }
        let destination = available_path(&directory, &self.target)?;
        // A separate staging file keeps the user's draft intact if persistence fails.
        let mut staged = NamedTempFile::new_in(self.draft.path())
            .context("could not stage model prompt save")?;
        staged
            .write_all(&bytes)
            .context("could not write staged model prompt")?;
        staged
            .as_file()
            .sync_all()
            .context("could not sync staged model prompt")?;
        staged
            .persist_noclobber(&destination)
            .with_context(|| format!("could not save model prompt {}", destination.display()))?;
        Ok(EditOutcome::Saved(destination))
    }
}

/// The frontmatter that names `target`, its fences included, with `ending`
/// after each line.
fn frontmatter(target: &NamedModel, mode: ModelPromptMode, ending: &str) -> Result<String> {
    #[derive(Serialize)]
    struct Fields<'a> {
        provider: &'a str,
        model: &'a str,
        mode: ModelPromptMode,
    }
    let yaml = serde_yaml_ng::to_string(&Fields {
        provider: &target.provider,
        model: &target.model,
        mode,
    })?;
    Ok(format!("---\n{yaml}---\n").replace('\n', ending))
}

/// The whole file that makes `body` the prompt of `target`, for a client
/// that sends no frontmatter. It keeps the frontmatter of `original`, the
/// file it replaces, byte for byte when that says the same, and else its
/// line endings. Fails rather than return a file a session would refuse.
pub(crate) fn compose(
    target: &NamedModel,
    mode: ModelPromptMode,
    body: &str,
    original: Option<&str>,
) -> Result<String> {
    let says_so = |source: &str| -> Result<bool> {
        let (names, prompt) = model_prompts::parse(Path::new("model prompt"), source)?;
        Ok(names.provider == target.provider
            && names.model == target.model
            && prompt.mode == mode
            && prompt.body == body)
    };
    let first_line = original
        .unwrap_or(body)
        .split_inclusive('\n')
        .next()
        .unwrap_or_default();
    let ending = if first_line.ends_with("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    if let Some((original, split)) =
        original.and_then(|original| Some((original, crate::frontmatter::split(original).ok()?)))
    {
        let mut kept = original[..original.len() - split.body.len()].to_owned();
        // The closing fence of a file without a body may end the file.
        if !kept.ends_with('\n') {
            kept.push_str(ending);
        }
        kept.push_str(body);
        if says_so(&kept).unwrap_or(false) {
            return Ok(kept);
        }
    }
    let written = frontmatter(target, mode, ending)? + body;
    if !says_so(&written)? {
        bail!(
            "provider {:?} and model {:?} cannot be written as YAML",
            target.provider,
            target.model
        );
    }
    Ok(written)
}

/// The one file that names `target` and its bytes, valid or not.
fn current_file(home: &Path, target: &NamedModel) -> Result<Option<(PathBuf, Vec<u8>)>> {
    let catalog = ModelPromptCatalog::read(home)?;
    // A file whose model could be read has bytes.
    Ok(catalog
        .only_file_naming(target)?
        .and_then(|file| Some((file.path.clone(), file.bytes.clone()?))))
}

/// Refuses a model prompt an edit cannot replace, before the editor opens too.
fn ensure_editable(path: &Path) -> Result<()> {
    let target = path
        .canonicalize()
        .with_context(|| format!("could not inspect model prompt {}", path.display()))?;
    if !target.is_file() {
        bail!("model prompt is not a regular file: {}", path.display());
    }
    ensure_writable(&target)
        .with_context(|| format!("model prompt is not writable: {}", path.display()))
}

/// Exclusive catalog lock, which every rho writer of the folder takes; its
/// error is `WouldBlock` while another holds it. The guard unlocks explicitly
/// on drop: a child process spawned elsewhere in Rho shares this lock until
/// it execs, so closing the handle alone can leave the catalog locked for the
/// next save.
pub(crate) fn lock_catalog(directory: &Path) -> io::Result<EditFileLock> {
    let path = directory.join(".edit.lock");
    if fs::symlink_metadata(&path)
        .is_ok_and(|metadata| metadata.is_symlink() || !metadata.is_file())
    {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            format!("{} is not a regular file", path.display()),
        ));
    }
    acquire_lock_file(&path)
}

/// [`lock_catalog`] for the editor, whose person reads the error.
fn lock_for_editor(directory: &Path) -> Result<EditFileLock> {
    lock_catalog(directory).map_err(|error| {
        let hint = match error.kind() {
            ErrorKind::WouldBlock => "; another edit may be saving",
            _ => "",
        };
        anyhow::Error::new(error).context(format!(
            "could not lock the model prompts in {}{hint}",
            directory.display()
        ))
    })
}

fn safe_part(value: &str) -> String {
    let mut output = String::new();
    let mut replacing = false;
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            output.push(ch);
            replacing = false;
        } else if !replacing {
            output.push('-');
            replacing = true;
        }
    }
    output
}

/// The path of a new file for `target`, where nothing is yet. Call it under
/// the catalog lock.
pub(crate) fn available_path(directory: &Path, target: &NamedModel) -> Result<PathBuf> {
    let mut stem = format!(
        "{}_{}",
        safe_part(&target.provider),
        safe_part(&target.model)
    );
    if stem.starts_with('.') {
        stem.insert(0, '_');
    }
    let mut suffix = None::<u64>;
    loop {
        let name = match suffix {
            None => format!("{stem}.md"),
            Some(number) => format!("{stem}-{number}.md"),
        };
        let path = directory.join(name);
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(path),
            Err(error) => {
                return Err(error).with_context(|| {
                    format!(
                        "could not inspect proposed model prompt path {}",
                        path.display()
                    )
                });
            }
            Ok(_) => {}
        }
        suffix = Some(match suffix {
            None => 2,
            Some(number) => number
                .checked_add(1)
                .context("model prompt filename suffix exhausted")?,
        });
    }
}

#[cfg(test)]
#[path = "model_prompt_edit_tests.rs"]
mod tests;
