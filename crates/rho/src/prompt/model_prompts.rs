//! The global model prompt files, and the rule for a broken one: it stops only
//! sessions on the model it names. Filenames do not determine identity.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::model_identity::PromptModel;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ModelPromptMode {
    #[default]
    Append,
    Replace,
}

impl ModelPromptMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Append => "append",
            Self::Replace => "replace",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModelPrompt {
    pub(crate) path: PathBuf,
    pub(crate) mode: ModelPromptMode,
    pub(crate) body: String,
    /// Lowercase SHA-256 of the complete file, including frontmatter.
    pub(crate) sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Frontmatter {
    #[serde(deserialize_with = "deserialize_identifier")]
    pub(super) provider: String,
    #[serde(deserialize_with = "deserialize_identifier")]
    pub(super) model: String,
    #[serde(default)]
    mode: ModelPromptMode,
}

fn deserialize_identifier<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let value = serde_yaml_ng::Value::deserialize(deserializer)?;
    match value {
        serde_yaml_ng::Value::String(value)
            if !value.is_empty() && !value.chars().any(char::is_whitespace) =>
        {
            Ok(value)
        }
        _ => Err(serde::de::Error::custom(
            "expected a nonempty exact identifier without whitespace",
        )),
    }
}

/// The model a file is for, as its frontmatter names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NamedModel {
    pub(crate) provider: String,
    pub(crate) model: String,
}

/// One `.md` file of the folder, valid or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModelPromptFile {
    pub(crate) path: PathBuf,
    /// `None` when the file could not be read, such as a dangling link.
    pub(crate) bytes: Option<Vec<u8>>,
    /// `None` when provider and model can't both be read, so the file can
    /// match no session. A file can name a model and still be broken.
    pub(crate) names: Option<NamedModel>,
    /// The prompt, or why the file is broken.
    pub(crate) prompt: Result<ModelPrompt, String>,
}

/// Why one or more files are not used. It stops sessions on the model it
/// names, and is a warning to every other session.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ModelPromptProblem {
    #[error("invalid model prompt {}: {reason}", path.display())]
    Broken {
        path: PathBuf,
        names: Option<NamedModel>,
        reason: String,
    },
    /// Two or more files name one model, valid or not.
    #[error("duplicate model prompt for {}/{} in {}", names.provider, names.model, join_paths(paths))]
    Duplicate {
        names: NamedModel,
        paths: Vec<PathBuf>,
    },
}

impl ModelPromptProblem {
    /// The model whose sessions it stops.
    pub(crate) fn names(&self) -> Option<&NamedModel> {
        match self {
            Self::Broken { names, .. } => names.as_ref(),
            Self::Duplicate { names, .. } => Some(names),
        }
    }
}

fn join_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(" and ")
}

/// Every `.md` file of the folder, in file name order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ModelPromptCatalog {
    pub(crate) files: Vec<ModelPromptFile>,
}

/// What the catalog holds for a session on one model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SelectedModelPrompt {
    /// `None` runs the default prompt.
    pub(crate) prompt: Option<ModelPrompt>,
    /// Problems with files that are not for this model, which are ignored.
    pub(crate) ignored: Vec<ModelPromptProblem>,
}

/// The folder of the user's model prompt files, under `home`.
pub(crate) fn directory(home: &Path) -> PathBuf {
    home.join(".rho/model-prompts")
}

impl ModelPromptCatalog {
    /// Reads the folder under `home`. A broken file is an entry, not an error;
    /// only a folder that can't be read fails, since any model's file may be
    /// in it. A missing folder is empty.
    pub(crate) fn read(home: &Path) -> Result<Self> {
        let directory = directory(home);
        let unreadable = || {
            format!(
                "could not read model prompt directory {}",
                directory.display()
            )
        };
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error).with_context(unreadable),
        };
        let mut paths = Vec::new();
        for entry in entries {
            let path = entry.with_context(unreadable)?.path();
            if path.extension().is_some_and(|extension| extension == "md") {
                paths.push(path);
            }
        }
        paths.sort();
        Ok(Self {
            files: paths
                .into_iter()
                .filter_map(ModelPromptFile::read)
                .collect(),
        })
    }

    /// The one file that names this model, valid or not, or the problem that
    /// several do.
    pub(crate) fn only_file_naming(
        &self,
        names: &NamedModel,
    ) -> Result<Option<&ModelPromptFile>, ModelPromptProblem> {
        let files: Vec<_> = self
            .files
            .iter()
            .filter(|file| file.names.as_ref() == Some(names))
            .collect();
        match files[..] {
            [] => Ok(None),
            [file] => Ok(Some(file)),
            _ => Err(ModelPromptProblem::Duplicate {
                names: names.clone(),
                paths: files.iter().map(|file| file.path.clone()).collect(),
            }),
        }
    }

    /// Why `file`, one of the catalog's, is not used; `None` when it is.
    pub(crate) fn problem_with(&self, file: &ModelPromptFile) -> Option<ModelPromptProblem> {
        if let Some(Err(duplicate)) = file
            .names
            .as_ref()
            .map(|names| self.only_file_naming(names))
        {
            return Some(duplicate);
        }
        file.prompt
            .as_ref()
            .err()
            .map(|reason| ModelPromptProblem::Broken {
                path: file.path.clone(),
                names: file.names.clone(),
                reason: reason.clone(),
            })
    }

    /// Every problem once: files that name the same model share one.
    pub(crate) fn problems(&self) -> Vec<ModelPromptProblem> {
        let mut problems = Vec::new();
        for problem in self.files.iter().filter_map(|file| self.problem_with(file)) {
            if !problems.contains(&problem) {
                problems.push(problem);
            }
        }
        problems
    }

    /// The rule for a session on `model`: a problem with a file that names it
    /// refuses the session, and any other is only reported.
    pub(crate) fn select(
        &self,
        model: &NamedModel,
    ) -> Result<SelectedModelPrompt, ModelPromptProblem> {
        let (own, ignored): (Vec<_>, Vec<_>) = self
            .problems()
            .into_iter()
            .partition(|problem| problem.names() == Some(model));
        if let Some(problem) = own.into_iter().next() {
            return Err(problem);
        }
        let prompt = self
            .only_file_naming(model)?
            .and_then(|file| file.prompt.as_ref().ok().cloned());
        Ok(SelectedModelPrompt { prompt, ignored })
    }
}

impl ModelPromptFile {
    /// The file at `path`, or `None` for a folder or another thing that is
    /// not a file.
    fn read(path: PathBuf) -> Option<Self> {
        let bytes = match fs::metadata(&path) {
            Ok(metadata) if !metadata.is_file() => return None,
            Ok(_) => fs::read(&path),
            Err(error) => Err(error),
        };
        Some(match bytes {
            Ok(bytes) => Self::parse(path, bytes),
            Err(error) => Self {
                path,
                bytes: None,
                names: None,
                prompt: Err(format!("could not read the file: {error}")),
            },
        })
    }

    fn parse(path: PathBuf, bytes: Vec<u8>) -> Self {
        let (names, prompt) = match std::str::from_utf8(&bytes) {
            Ok(source) => (
                named_model(source),
                parse(&path, source)
                    .map(|(_, prompt)| prompt)
                    .map_err(|error| format!("{error:#}")),
            ),
            Err(error) => (None, Err(format!("the file is not UTF-8: {error}"))),
        };
        Self {
            path,
            bytes: Some(bytes),
            names,
            prompt,
        }
    }
}

/// The model `source`'s frontmatter names, whatever else is wrong with it.
fn named_model(source: &str) -> Option<NamedModel> {
    /// [`Frontmatter`]'s identity alone: unknown and bad fields don't matter.
    #[derive(Deserialize)]
    struct Identity {
        #[serde(deserialize_with = "deserialize_identifier")]
        provider: String,
        #[serde(deserialize_with = "deserialize_identifier")]
        model: String,
    }
    let split = crate::frontmatter::split(source).ok()?;
    let Identity { provider, model } = serde_yaml_ng::from_str(split.yaml).ok()?;
    Some(NamedModel { provider, model })
}

/// [`ModelPromptCatalog::select`] for `model`, from the folder under `home`.
/// External CLI runtimes own their prompts and never read it.
pub(crate) fn load(home: Option<&Path>, model: &PromptModel) -> Result<SelectedModelPrompt> {
    let model = match model {
        PromptModel::Rho { provider, model } => NamedModel {
            provider: provider.clone(),
            model: model.clone(),
        },
        PromptModel::ExternalCli { .. } => return Ok(SelectedModelPrompt::default()),
    };
    let Some(home) = home else {
        return Ok(SelectedModelPrompt::default());
    };
    Ok(ModelPromptCatalog::read(home)?.select(&model)?)
}

pub(super) fn parse(path: &Path, source: &str) -> Result<(Frontmatter, ModelPrompt)> {
    use crate::frontmatter::FrontmatterError;
    let split = match crate::frontmatter::split(source) {
        Ok(split) => split,
        Err(FrontmatterError::MissingOpening) => {
            bail!("required YAML frontmatter must begin with --- on the first line")
        }
        Err(FrontmatterError::MissingClosing) => {
            bail!("missing closing YAML frontmatter delimiter")
        }
    };
    let frontmatter =
        serde_yaml_ng::from_str::<Frontmatter>(split.yaml).context("invalid YAML frontmatter")?;
    if split.body.trim().is_empty() {
        bail!("model prompt body must not be empty");
    }
    let mode = frontmatter.mode;
    Ok((
        frontmatter,
        ModelPrompt {
            path: path.to_owned(),
            mode,
            body: split.body.to_owned(),
            sha256: hex::encode(Sha256::digest(source.as_bytes())),
        },
    ))
}

#[cfg(test)]
#[path = "model_prompts_tests.rs"]
mod tests;
