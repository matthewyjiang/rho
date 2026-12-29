//! The run's agy custom agent, which carries the tool allowlist agy enforces.
//!
//! agy 1.5.0 discovers custom agents only under `.agents/agents/` in a
//! workspace root, `~/.gemini/config/agents/`, or a plugin; it ignores a path
//! passed to `--agent`. So each run writes its own workspace root under the
//! run directory and passes `--add-dir <root> --agent <name>`, touching
//! neither the user's project nor their agy config. The added root is visible
//! to the agent but holds only this file.
//!
//! The project is a workspace root too, so its `.agents/agents/` is searched
//! as well. Each run's name is random, so a project cannot ship an agent that
//! shadows it.
//!
//! agy silently falls back to its default agent (every built-in) when the
//! named agent is not found or its file is rejected. A failed write fails the
//! run before spawn, and rho refuses a conversation on any other agent (see
//! `agent_check`).
//!
//! `mcpServers:` takes one mapping per server, `- name: <server>`, by the
//! name the session declared it under. agy rejects a file that lists plain
//! names.
//!
//! Without `inheritMcp: false`, an agent that lists no servers gets the
//! person's own, those of their agy config and plugins. So every run's file
//! says it, and a run gets only what its definition lists. agy still starts
//! the person's servers, but offers the agent none of their tools and refuses
//! it their resources.
//!
//! This holds on every agy release from 1.5.0 to 1.6.2; for plugins it was
//! checked on those two.

use std::{
    io,
    path::{Path, PathBuf},
};

use crate::antigravity_runtime::tools::AntigravityTool;

/// One run's agent: the workspace root for `--add-dir` and the name for
/// `--agent`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunAgent {
    pub(crate) root: PathBuf,
    pub(crate) name: String,
}

/// Write a freshly named agent under `run_dir`, with `tools` and the MCP
/// servers `mcp_servers`.
pub(crate) fn write(
    run_dir: &Path,
    tools: &[AntigravityTool],
    mcp_servers: &[&str],
) -> io::Result<RunAgent> {
    let name = format!("rho-run-{}", uuid::Uuid::new_v4().simple());
    let root = run_dir.join("agy");
    let agents = root.join(".agents").join("agents");
    std::fs::create_dir_all(&agents)?;
    std::fs::write(
        agents.join(format!("{name}.md")),
        render(&name, tools, mcp_servers),
    )?;
    Ok(RunAgent { root, name })
}

/// The agent Markdown. The body is empty: agy keeps its default system
/// prompt, which Rho's prompt policy appends to (see `policy`).
fn render(name: &str, tools: &[AntigravityTool], mcp_servers: &[&str]) -> String {
    let mut out =
        format!("---\nname: {name}\ndescription: Rho delegated run.\ninheritMcp: false\ntools:\n");
    for tool in tools {
        out.push_str("  - ");
        out.push_str(tool.as_name());
        out.push('\n');
    }
    if !mcp_servers.is_empty() {
        out.push_str("mcpServers:\n");
        for server in mcp_servers {
            out.push_str("  - name: ");
            out.push_str(server);
            out.push('\n');
        }
    }
    out.push_str("---\n");
    out
}

#[cfg(test)]
#[path = "agent_file_tests.rs"]
mod tests;
