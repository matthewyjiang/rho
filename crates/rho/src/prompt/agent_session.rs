//! The instructions rho gives an agent that runs a daemon session on
//! another runtime (Claude Code, Antigravity): its session definition's
//! own text, then how to write for rho's clients, then the AGENTS.md files
//! the agent does not read itself.
//!
//! The agent keeps its own system prompt and tools, so rho's base prompt,
//! per-model prompt files and tool-usage guidance stay out.

use std::path::Path;

use super::{
    agent_instruction_paths, project_instructions::AGENTS_MD_HEADER, push_context_file,
    read_existing_files, RENDERING_GUIDANCE,
};

/// Whether the agent's runtime reads the project's AGENTS.md files itself.
/// The user's `~/.rho/AGENTS.md` is rho's, which no runtime reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProjectInstructionFiles {
    /// The agent reads them: rho leaves them out.
    ReadByAgent,
    /// rho puts them in its instructions.
    FromRho,
}

/// The instructions for an agent whose session `definition` text describes,
/// working in `cwd`, with `home`'s `~/.rho/AGENTS.md`.
pub(crate) fn agent_session_instructions(
    definition: &str,
    cwd: &Path,
    home: Option<&Path>,
    project: ProjectInstructionFiles,
) -> String {
    let mut text = definition.trim_end().to_owned();
    text.push('\n');
    text.push_str(RENDERING_GUIDANCE);
    let paths = match project {
        ProjectInstructionFiles::FromRho => agent_instruction_paths(cwd, &[], home),
        ProjectInstructionFiles::ReadByAgent => {
            home.map(crate::paths::user_agents_md).into_iter().collect()
        }
    };
    let files = read_existing_files(paths);
    if !files.is_empty() {
        text.push_str(AGENTS_MD_HEADER);
        for (path, contents) in &files {
            push_context_file(&mut text, "agents_instructions", path, contents);
        }
    }
    text
}
