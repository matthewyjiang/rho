//! The MCP client of each runtime the tools are served to: how it names them,
//! and how much of a description and a result it keeps.

use rho_other_agents::acp_runtime::agent_tools::McpToolNaming;

/// The longest MCP tool description Claude Code keeps whole; it cuts the
/// rest. Receipt: the Claude Agent SDK bundled with claude-agent-acp
/// 0.114.0 (`@anthropic-ai/claude-agent-sdk-linux-x64/claude`) caps a
/// description at `Q3r = 4096` characters by default, `Z3r = 16384` for a
/// tool its tool search defers (`Jle(deferred)`), unless
/// `CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH` says otherwise. Whether a tool
/// is deferred is Claude's choice, so every served tool fits the default.
pub const CLAUDE_MCP_DESCRIPTION_LIMIT: usize = 4096;

/// The longest MCP tool description agy is known to keep whole: no cap,
/// as far as measured. Receipt: agy 1.5.21 (ACP server 1.5.21) handed its
/// model a stdio server's 20,000-character description whole, the model
/// quoting the code at its end. A tripwire for a description past what was
/// seen, not a cut agy makes.
const ANTIGRAVITY_MCP_DESCRIPTION_KEPT: usize = 20_000;

/// The longest MCP tool result Claude Code keeps in the conversation: past
/// it, it saves the result to a file and gives the agent the path and a
/// preview. Receipt: Claude Code 2.1.333, bundled with claude-agent-acp
/// 0.114.0, saves an MCP result past `Qy = 50000` characters (the smaller
/// of that and the tool's `maxResultSizeChars`, 100,000), and passes one of
/// up to half of `MAX_MCP_OUTPUT_TOKENS` (25,000 by default) without
/// counting its tokens, at 4 characters each: 50,000 characters too. A flag
/// Anthropic sets remotely (`tengu_velvet_ibis`) can change both. Used as
/// bytes, which no text has fewer of than characters.
const CLAUDE_MCP_RESULT_LIMIT: usize = 50_000;

/// The longest MCP tool result, in bytes, agy keeps in the conversation:
/// past it, it saves the result to a file and gives the agent the path.
/// Receipt: read from agy 1.6.2's binary, not run: `mcpToolCall.callTool`
/// compares the result with `McpToolConfig.max_output_bytes`, `0x2800` in
/// agy's default config. Its 1.4.7 changelog names the same 10 KB.
const ANTIGRAVITY_MCP_RESULT_LIMIT: usize = 10_240;

/// The longest tool result Kiro keeps in the conversation: of a longer one
/// its model reads the first and last 500 characters, and the path of a file
/// with all of it. Receipt: github.com/dwalleck/cyril's wire audits of
/// `kiro-cli` 2.22.0, engine 0.66.0 (`docs/kiro-2.22.0-wire-audit.md`,
/// section 8), recorded with a shell command; the same handler covers
/// `mcp_*` tools (`docs/kiro-2.19.2-wire-audit.md`). Nobody recorded it for
/// an MCP tool, or on 3.13.0. It counts characters; used as bytes, as
/// [`CLAUDE_MCP_RESULT_LIMIT`] is.
const KIRO_MCP_RESULT_LIMIT: usize = 30_000;

/// The MCP client of the agent's runtime, which names the served tools
/// and keeps as much of their descriptions and results as it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum McpClient {
    ClaudeCode,
    Antigravity,
    Kiro,
}

impl McpClient {
    /// How the agent names the served tools.
    pub(super) fn naming(self) -> McpToolNaming {
        match self {
            Self::ClaudeCode => rho_other_agents::claude_runtime::MCP_TOOL_NAMING,
            Self::Antigravity => rho_other_agents::antigravity_runtime::policy::MCP_TOOL_NAMING,
            Self::Kiro => rho_other_agents::kiro_runtime::policy::MCP_TOOL_NAMING,
        }
    }

    /// The longest description the agent is known to keep whole; `None`
    /// where nobody measured one.
    pub(super) fn description_limit(self) -> Option<usize> {
        match self {
            Self::ClaudeCode => Some(CLAUDE_MCP_DESCRIPTION_LIMIT),
            Self::Antigravity => Some(ANTIGRAVITY_MCP_DESCRIPTION_KEPT),
            Self::Kiro => None,
        }
    }

    /// The longest tool result, in bytes, the agent keeps whole.
    pub(super) fn result_limit(self) -> usize {
        match self {
            Self::ClaudeCode => CLAUDE_MCP_RESULT_LIMIT,
            Self::Antigravity => ANTIGRAVITY_MCP_RESULT_LIMIT,
            Self::Kiro => KIRO_MCP_RESULT_LIMIT,
        }
    }
}
