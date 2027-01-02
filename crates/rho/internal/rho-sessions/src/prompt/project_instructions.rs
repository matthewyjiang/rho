//! Cached AGENTS.md context, refreshed when entering a different session.

use std::{
    fmt, io,
    path::{Path, PathBuf},
};

use super::{push_context_file, PromptSource, PromptSourceKind};

/// Heads one chain of AGENTS.md files in a prompt.
const AGENTS_MD_HEADER: &str = "\nAdditional instructions from AGENTS.md files follow. More specific files appear later and take precedence:\n";

/// Heads the AGENTS.md files of a session with `added_dirs`. Separate chains
/// are concatenated once directories are added, so "later wins" would let
/// one tree's root override another's leaf.
pub(super) fn agents_md_header(added_dirs: &[PathBuf]) -> &'static str {
    if added_dirs.is_empty() {
        AGENTS_MD_HEADER
    } else {
        "\nAdditional instructions from AGENTS.md files follow. The user's global file applies everywhere. Each project file applies to its own directory and everything below it. Where files conflict, the file in the deeper directory takes precedence; files in unrelated directories do not override each other:\n"
    }
}

/// Lists the directories a session added, if any.
pub(super) fn push_added_dirs(text: &mut String, added_dirs: &[PathBuf]) {
    if added_dirs.is_empty() {
        return;
    }
    text.push_str("\nAdditional workspace directories added for this session:\n");
    for dir in added_dirs {
        text.push_str("- ");
        text.push_str(&crate::paths::prompt_data(dir));
        text.push('\n');
    }
}

/// Candidate AGENTS.md paths, existing or not, in load order: global,
/// project, then added directories. Each added directory contributes its own
/// git-root-to-directory chain; a file already listed (a shared monorepo root,
/// for example) loads once. Precedence holds only within a chain, so the
/// prompt states it by directory depth.
pub(super) fn agent_instruction_paths(
    cwd: &Path,
    added_dirs: &[PathBuf],
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(home) = home {
        paths.push(crate::paths::user_agents_md(home));
    }
    for dir in std::iter::once(cwd).chain(added_dirs.iter().map(PathBuf::as_path)) {
        for path in crate::workspace::project_ancestor_dirs(dir)
            .into_iter()
            .map(|path| path.join("AGENTS.md"))
        {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

/// An AGENTS.md file that is there but could not be read, for the person and
/// never for the model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnreadInstructions {
    path: PathBuf,
    reason: String,
}

impl fmt::Display for UnreadInstructions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "could not read {}, so its instructions are left out: {}",
            rho_other_agents::paths::display(&self.path),
            self.reason
        )
    }
}

/// What a session read of its AGENTS.md files.
#[derive(Clone, Default)]
pub(super) struct InstructionFiles {
    pub(super) read: Vec<(PathBuf, String)>,
    pub(super) unread: Vec<UnreadInstructions>,
}

impl InstructionFiles {
    pub(super) fn load(paths: Vec<PathBuf>) -> Self {
        let mut files = Self::default();
        for path in paths {
            files.add(path);
        }
        files
    }

    /// Reads the file at `path`, if there is one.
    fn add(&mut self, path: PathBuf) {
        let contents = match std::fs::metadata(&path) {
            Ok(metadata) if !metadata.is_file() => return,
            Ok(_) => std::fs::read_to_string(&path),
            Err(error) => Err(error),
        };
        match contents {
            Ok(contents) => self.read.push((path, contents)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => self.unread.push(UnreadInstructions {
                path,
                reason: error.to_string(),
            }),
        }
    }
}

#[derive(Clone)]
pub(super) struct ProjectInstructions {
    cwd: PathBuf,
    /// Added workspace directories whose AGENTS.md chains also load.
    added_dirs: Vec<PathBuf>,
    files: InstructionFiles,
}

impl ProjectInstructions {
    pub(super) fn new(cwd: &Path, home: Option<&Path>) -> Self {
        Self {
            cwd: cwd.to_path_buf(),
            added_dirs: Vec::new(),
            files: InstructionFiles::load(agent_instruction_paths(cwd, &[], home)),
        }
    }

    /// Replaces the added directories. Files already loaded keep their cached
    /// contents; only new candidates are read. Returns the newly loaded files,
    /// in prompt order.
    pub(super) fn set_added_dirs(
        &mut self,
        added_dirs: &[PathBuf],
        home: Option<&Path>,
    ) -> Vec<(PathBuf, String)> {
        if self.added_dirs == added_dirs {
            return Vec::new();
        }
        self.added_dirs = added_dirs.to_vec();
        let previous = std::mem::take(&mut self.files);
        let mut loaded = Vec::new();
        for path in agent_instruction_paths(&self.cwd, &self.added_dirs, home) {
            match previous.read.iter().find(|(cached, _)| *cached == path) {
                Some(file) => self.files.read.push(file.clone()),
                None => {
                    let before = self.files.read.len();
                    self.files.add(path);
                    loaded.extend_from_slice(&self.files.read[before..]);
                }
            }
        }
        loaded
    }

    /// The files the prompt lacks because they could not be read.
    pub(super) fn unread(&self) -> &[UnreadInstructions] {
        &self.files.unread
    }

    pub(super) fn append_to(&self, text: &mut String, sources: &mut Vec<PromptSource>) {
        if !self.added_dirs.is_empty() {
            let start = text.len();
            push_added_dirs(text, &self.added_dirs);
            sources[0].bytes += text.len() - start;
        }
        if self.files.read.is_empty() {
            return;
        }
        let start = text.len();
        text.push_str(agents_md_header(&self.added_dirs));
        sources[0].bytes += text.len() - start;
        for (path, contents) in &self.files.read {
            let start = text.len();
            push_context_file(text, "agents_instructions", path, contents);
            sources.push(PromptSource {
                kind: PromptSourceKind::Agents,
                path: Some(path.display().to_string()),
                bytes: text.len() - start,
            });
        }
    }
}

/// Model context and transcript notice for a directory added mid-session.
///
/// The live system prompt stays fixed for prompt-cache stability, so the
/// directory and any AGENTS.md files it brings arrive as appended context.
pub fn added_dir_context(dir: &Path, files: &[(PathBuf, String)]) -> (String, String) {
    let mut model = format!(
        "[workspace directory added]\n\nThe user added {} to this session's workspace scope. Reads there follow the same permission rules as the working directory.\n",
        crate::paths::prompt_data(dir),
    );
    if !files.is_empty() {
        model.push_str(
            "\nAdditional instructions from AGENTS.md files follow. They apply to work under that directory:\n",
        );
        for (path, contents) in files {
            push_context_file(&mut model, "agents_instructions", path, contents);
        }
    }
    let display = format!("added directory {}", rho_other_agents::paths::display(dir));
    (model, display)
}

/// Model context and transcript notice for a directory removed mid-session,
/// whose instructions the live system prompt, or its adding, may still hold.
pub fn removed_dir_context(dir: &Path) -> (String, String) {
    let model = format!(
        "[workspace directory removed]\n\nThe user removed {} from this session's workspace scope. Access there follows the permission rules for paths outside the working directory again, and AGENTS.md instructions that came only with that directory no longer apply.\n",
        crate::paths::prompt_data(dir),
    );
    let display = format!(
        "removed directory {}",
        rho_other_agents::paths::display(dir)
    );
    (model, display)
}
