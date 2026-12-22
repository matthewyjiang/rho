//! Kiro's per-run fence: which tools a run has, which permission rules bind
//! them, and who answers the requests Kiro sends.
//!
//! Each run sends Kiro an agent of rho's ([`KiroFence::agent`]) in
//! `_meta.kiro.customAgents`, whose tools and rules follow the rho mode:
//!
//! | Rho mode | tools | allowed | asked | denied | requests |
//! |---|---|---|---|---|---|
//! | Plan | read, web, rho's | workspace reads, web | | writes, shell, sub-agents, other MCP servers, other reads | rejected |
//! | Supervised | all | workspace reads, web | writes, shell, sub-agents, other MCP servers, other reads | | the person's |
//! | Bypass | all | all | | | approved once |
//!
//! Kiro takes the strictest rule of any scope, deny before ask before allow
//! (its permissions guide, "Scopes"), so rho's `ask` and `deny` outrank an
//! allow the person saved in Kiro. Workspace reads need their `allow`: with
//! no rule Kiro asks before a plain read (recorded by Kiro Crew, Kiro agent
//! 0.66.43), which Plan would reject.
//!
//! A hook on the person's machine can approve a call before rho sees a
//! request, so Plan and Supervised start Kiro with the workspace untrusted
//! ([`WorkspaceTrust`]), where Kiro runs no hooks.
//!
//! rho's own tools are not the fence's to decide: rho decides each call as
//! it runs (see [`super::policy`]).
//!
//! Auto and Allow edits are refused: nothing here holds Kiro to what they
//! promise. Supervised needs a person to ask.

use agent_client_protocol::v1::schema::RequestPermissionRequest;
use serde_json::{json, Value};

use crate::{
    acp_runtime::{
        agent_tools::SERVER_NAME,
        permission::{Asking, PermissionDecision},
        person::Attendance,
    },
    permission::PermissionMode,
    prompt::agent_session::ProjectInstructionFiles,
};

use super::kiro_meta;

/// The id of the agent rho sends, and so of the session mode a run selects.
/// The same in every rho mode: Kiro keeps a session's mode by id, so a
/// session reopened in another rho mode still finds it. Unlike any name a
/// person would give an agent of their own.
pub(crate) const AGENT_ID: &str = "rho-fenced-agent";

/// What Kiro calls a change it already made, put to the person for review
/// when its `autopilot` is off.
const REVIEW_CHANGES: &str = "Review changes";

/// The categories of tools a run in Plan must not have.
const CHANGING_TOOL_TAGS: [&str; 2] = ["write", "shell"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FenceMode {
    Plan,
    Supervised,
    Bypass,
}

/// How a run has Kiro treat its workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkspaceTrust {
    /// Kiro loads nothing of the workspace's own (steering, skills, MCP
    /// servers, agents), runs no hooks, and asks before every command and
    /// MCP call even where a saved rule allows it.
    Untrusted,
    /// As Kiro treats it unasked.
    KiroDefault,
}

/// The fence for one run. Only [`KiroFence::new`] constructs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KiroFence {
    mode: FenceMode,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum KiroFenceError {
    #[error(
        "kiro agents run only in Plan, Supervised, or Bypass, not {0}: Rho cannot hold Kiro to what {0} approves on its own"
    )]
    ModeUnsupported(PermissionMode),
    #[error(
        "kiro agents cannot run in Supervised unattended: only a daemon session a person opened can ask for approval; use Plan or Bypass"
    )]
    NobodyToAsk,
}

impl KiroFence {
    /// Gates `mode` for a run that `attendance` describes.
    pub(crate) fn new(
        mode: PermissionMode,
        attendance: Attendance,
    ) -> Result<Self, KiroFenceError> {
        let mode = match (mode, attendance) {
            (PermissionMode::Plan, _) => FenceMode::Plan,
            (PermissionMode::Supervised, Attendance::Attended) => FenceMode::Supervised,
            (PermissionMode::Supervised, Attendance::Unattended) => {
                return Err(KiroFenceError::NobodyToAsk)
            }
            (PermissionMode::Bypass, _) => FenceMode::Bypass,
            (PermissionMode::Auto | PermissionMode::AllowEdits, _) => {
                return Err(KiroFenceError::ModeUnsupported(mode))
            }
        };
        Ok(Self { mode })
    }

    pub(crate) fn workspace_trust(self) -> WorkspaceTrust {
        match self.mode {
            FenceMode::Plan | FenceMode::Supervised => WorkspaceTrust::Untrusted,
            FenceMode::Bypass => WorkspaceTrust::KiroDefault,
        }
    }

    /// The value of Kiro's `autopilot` option: off, Kiro asks for a review
    /// of each change it made.
    pub(crate) fn autopilot(self) -> &'static str {
        match self.mode {
            FenceMode::Plan | FenceMode::Supervised => "off",
            FenceMode::Bypass => "on",
        }
    }

    /// rho's agent, as `_meta.kiro.customAgents` takes it. `prompt` goes
    /// after Kiro's own system prompt.
    pub(crate) fn agent(self, prompt: &str) -> Value {
        json!({
            "id": AGENT_ID,
            "name": AGENT_ID,
            "description": "The agent rho runs this session as.",
            "prompt": prompt,
            "tools": self.tools(),
            "permissions": {"rules": self.rules()},
            // In Plan rho's is the only MCP server. Elsewhere one of the
            // person's asks, or runs as they allowed everything.
            "includeMcpJson": match self.mode {
                FenceMode::Plan => false,
                FenceMode::Supervised | FenceMode::Bypass => true,
            },
        })
    }

    fn tools(self) -> Vec<String> {
        match self.mode {
            FenceMode::Plan => vec!["read".into(), "web".into(), format!("@{SERVER_NAME}")],
            FenceMode::Supervised | FenceMode::Bypass => vec!["*".into()],
        }
    }

    fn rules(self) -> Value {
        // What a run in Plan is refused, and one in Supervised asks for.
        let beyond_reading = match self.mode {
            FenceMode::Plan => "deny",
            FenceMode::Supervised => "ask",
            FenceMode::Bypass => return json!([{"capability": "all", "effect": "allow"}]),
        };
        // `.` is the workspace's root itself, as a search of all of it
        // names it.
        let workspace = [".", "./**"];
        json!([
            {"capability": "fs_read", "match": workspace, "effect": "allow"},
            {"capability": "web_fetch", "effect": "allow"},
            {"capability": "web_search", "effect": "allow"},
            {
                "capability": "fs_read",
                "match": ["**"],
                "exclude": workspace,
                "effect": beyond_reading,
            },
            {"capability": "fs_write", "effect": beyond_reading},
            {"capability": "shell", "effect": beyond_reading},
            {"capability": "subagent", "effect": beyond_reading},
            {
                "capability": "mcp",
                "match": ["*"],
                "exclude": [format!("{SERVER_NAME}/*")],
                "effect": beyond_reading,
            },
        ])
    }

    /// Whether a run may have the tools Kiro tags `tag`.
    pub(crate) fn admits_tool_tag(self, tag: &str) -> bool {
        match self.mode {
            FenceMode::Plan => !CHANGING_TOOL_TAGS.contains(&tag),
            FenceMode::Supervised | FenceMode::Bypass => true,
        }
    }

    /// Answers one permission request, other than for a tool of rho's.
    pub(crate) fn decide(self, request: &RequestPermissionRequest) -> PermissionDecision {
        // A question of Kiro's offers its answers as things to allow. Rho
        // has no way to put it, and picking one would answer it.
        if is_question(request) {
            return PermissionDecision::Reject;
        }
        match self.mode {
            FenceMode::Plan => PermissionDecision::Reject,
            // The person approved the change before Kiro made it.
            FenceMode::Supervised if is_review_of_a_made_change(request) => {
                PermissionDecision::AllowOnce
            }
            FenceMode::Supervised => PermissionDecision::AskPerson(Asking::Tool),
            FenceMode::Bypass => PermissionDecision::AllowOnce,
        }
    }
}

fn is_question(request: &RequestPermissionRequest) -> bool {
    kiro_meta(request.meta.as_ref(), "askKind").and_then(Value::as_str) == Some("question")
}

/// Whether `request` is exactly the review Kiro asks for after a change it
/// already made. Anything else about it, such as the consent a tool call
/// asks for, makes it a request like any other.
fn is_review_of_a_made_change(request: &RequestPermissionRequest) -> bool {
    let mut options: Vec<_> = request
        .options
        .iter()
        .map(|option| option.option_id.to_string())
        .collect();
    options.sort_unstable();
    request.tool_call.fields.title.as_deref() == Some(REVIEW_CHANGES)
        && options == ["accept", "reject"]
        && kiro_meta(request.meta.as_ref(), "consent").is_none()
}

/// Whether Kiro reads the project's `AGENTS.md` files itself in a run in
/// `mode`: not in an untrusted workspace.
pub(crate) fn project_instructions(mode: PermissionMode) -> ProjectInstructionFiles {
    match mode {
        PermissionMode::Bypass => ProjectInstructionFiles::ReadByAgent,
        PermissionMode::Plan
        | PermissionMode::Supervised
        // Refused before a run ([`KiroFence::new`]).
        | PermissionMode::Auto
        | PermissionMode::AllowEdits => ProjectInstructionFiles::FromRho,
    }
}

#[cfg(test)]
#[path = "fence_tests.rs"]
mod tests;
