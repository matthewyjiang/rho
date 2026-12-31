use std::sync::Arc;

use pretty_assertions::assert_eq;

use super::{restore, write};
use rho_other_agents::permission::PermissionMode;
use rho_sessions::{
    agent::{AgentCapabilities, AgentCatalog},
    app::agent_binding::{AgentBinder, AgentInvocation, AgentRole, ExternalAgent},
    session_environment::SessionEnvironment,
};

/// Claude Code's session agent, bound as a daemon session's root is.
pub(in crate::app::daemon_host::sessions) fn claude_code(cwd: &std::path::Path) -> ExternalAgent {
    let environment = SessionEnvironment::default();
    let catalog = AgentCatalog::discover(cwd, environment.project_trust()).unwrap();
    let definition = catalog.find("claude-cli").unwrap().definition.clone();
    AgentBinder::bind_with_credentials(
        Arc::new(definition),
        AgentInvocation {
            role: AgentRole::DaemonRoot,
            available_tools: AgentCapabilities::new(Default::default()),
        },
        &rho_sessions::config::Config::default(),
        /*model_override*/ None,
        environment.credentials().as_ref(),
    )
    .unwrap()
    .into_external()
    .unwrap()
}

// Covers: a session an agent runs reopens in the mode its folder keeps; one
// a handoff moved to the agent whose folder keeps none, in the mode the
// handoff left it, never in the one the agent was bound in.
// Kills: `restore` without `handed_off_mode` (a handed-off session runs in
// the agent's bound mode).
// Owner: daemon sessions on an external runtime (folder settings).
#[test]
fn a_reopened_session_runs_in_its_kept_or_handed_off_mode() {
    let cwd = tempfile::tempdir().unwrap();
    let bound = claude_code(cwd.path()).permission_mode();
    let cases = [
        (
            "a handed-off session runs in its mode",
            /*kept*/ None,
            Some(PermissionMode::Plan),
            PermissionMode::Plan,
        ),
        (
            "the folder's mode wins",
            Some(PermissionMode::Bypass),
            Some(PermissionMode::Plan),
            PermissionMode::Bypass,
        ),
        ("another runs in the bound mode", None, None, bound),
    ];

    for (name, kept, handed_off_mode, expected) in cases {
        let folder = tempfile::tempdir().unwrap();
        if let Some(mode) = kept {
            let mut agent = claude_code(cwd.path());
            agent.set_permission_mode(mode).unwrap();
            write(folder.path(), &agent).unwrap();
        }
        let mut agent = claude_code(cwd.path());
        restore(&mut agent, folder.path(), handed_off_mode).unwrap();
        assert_eq!(agent.permission_mode(), expected, "{name}");
    }
}

// Covers: a handoff readies the agent's folder from scratch: what an agent
// that ran there before left (its conversation's status, its journal, its
// mode, its choices for the sessions it starts) goes, and the mode the
// handoff settled on is what a reopen reads.
// Owner: daemon sessions on an external runtime (folder settings).
#[test]
fn a_handoff_leaves_the_agents_folder_with_only_its_settled_mode() {
    let cwd = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let mut earlier = claude_code(cwd.path());
    earlier.set_permission_mode(PermissionMode::Bypass).unwrap();
    write(folder.path(), &earlier).unwrap();
    for left in ["result.json", "attach.jsonl", "started_sessions.json"] {
        std::fs::write(folder.path().join(left), "{}").unwrap();
    }
    let mut agent = claude_code(cwd.path());
    agent.set_permission_mode(PermissionMode::Plan).unwrap();

    super::reset(folder.path(), &agent, /*unanswered*/ None).unwrap();

    let mut left: Vec<_> = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(
        (left, super::kept_permission_mode(folder.path())),
        (
            vec![super::AGENT_SETTINGS_FILE.to_owned()],
            Some(rho_protocol::PermissionMode::Plan)
        )
    );
}
