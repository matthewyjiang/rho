//! A session whose engine changes mid-conversation: a handoff
//! (`StoredCompactionFacts::handoff`) moves its turns to another model or
//! runtime, in place, under the same id. The header's engine
//! ([`super::SessionEngine`]) is what the session was created on.
//!
//! - **Runtime** follows the branch: the latest handoff on the active
//!   branch names the runtime that runs the session's turns now
//!   ([`Session::handed_off_runtime`]), else the header's engine does.
//!   [`Session::engine`] reads the engine that follows: one a handoff
//!   moved to an agent of another runtime runs as a session created on that
//!   agent does, its artifacts in its folder ([`engine_after`]).
//! - **Model** follows the session, as for any model switch: its saved
//!   settings, which every save records on the newest node whichever
//!   branch is active, name it. A handoff's own node records the settings
//!   the session switches to, so a reopen right after it lands on the
//!   model it moved to; a later switch with nothing to hand off writes no
//!   handoff, only settings.
//!
//! A handoff that moves the turns to another runtime raises the file's
//! header to [`ENGINE_CHANGE_VERSION`] before its node is saved: a release
//! that predates it would reopen the session on the runtime the header
//! names, so it refuses the file instead. Only such files take that
//! version, so every other session still opens in an older release, one
//! whose handoffs kept the runtime as a plain compaction. One that keeps
//! the session's agent on the other runtime raises it to
//! [`KEPT_AGENT_VERSION`], for the same reason.

use std::path::Path;

use rho_protocol::{AgentRuntime, ContextHandoff, PermissionMode};
use rho_providers::model::Message;

use super::{
    agent_identity::{self, HeaderEngine},
    append_cursor::AppendCursor,
    layout::SessionUnit,
    loaded_history::{display_through, history_from_tree},
    persistence::{SessionEntry, ENGINE_CHANGE_VERSION, KEPT_AGENT_VERSION},
    resolve_saved,
    tree::{HandoffAgent, ProjectedMessage, RestoredNode, SessionTree, StoredCompactionFacts},
    RunArtifacts, Session, SessionEngine,
};

/// A session the latest handoff on its active branch moved from Rho's loop
/// to an agent on another runtime: that agent runs its turns from it on,
/// and keeps only what it ran itself.
pub struct HandedOff {
    pub handoff: ContextHandoff,
    /// The id of the agent that runs it since.
    pub agent: String,
    /// The rows its transcript shows through the handoff: what ran before
    /// the agent, which the agent's own record does not show.
    pub earlier: Vec<ProjectedMessage>,
    /// Its conversation as saved: the summary the handoff left, then each
    /// prompt and reply of the agent's since.
    pub history: Vec<Message>,
}

/// What runs a saved session's turns, read at once from its file.
pub struct TurnEngine {
    /// `None` for Rho's own loop.
    pub engine: Option<SessionEngine>,
    pub handed_off: Option<HandedOff>,
}

impl Session {
    /// The runtime the latest handoff on the session's active branch moved
    /// its turns to; `None` when no handoff there did, so they run on what
    /// the session was created on.
    pub(crate) fn handed_off_runtime(&self) -> anyhow::Result<Option<AgentRuntime>> {
        self.with_session_tree(|tree| Ok(tree.latest_handoff()?.map(|handoff| handoff.to.runtime)))
    }

    /// The agent runtime the latest handoff on the session's active branch
    /// moved its turns to, and which agent runs them there; `None` when none
    /// did, or moved them to Rho's loop or a runtime this rho does not know.
    pub fn handed_off_agent(
        &self,
    ) -> anyhow::Result<Option<(rho_other_agents::agent_runtime::AgentRuntime, HandoffAgent)>> {
        self.with_session_tree(|tree| {
            let Some((node, handoff)) = tree.latest_handoff_node()? else {
                return Ok(None);
            };
            Ok(agent_runtime(handoff.to.runtime).map(|runtime| (runtime, agent_after(node))))
        })
    }

    /// What runs this session's turns: `None` for Rho's own loop. A
    /// handoff to another runtime moves them there (see [`engine_after`]).
    pub fn engine(&self) -> anyhow::Result<Option<SessionEngine>> {
        let HeaderEngine { version, engine } = agent_identity::read_header_engine(&self.path)?;
        if version < ENGINE_CHANGE_VERSION {
            return Ok(engine);
        }
        let rho_home = rho_other_agents::paths::rho_dir()?;
        self.with_session_tree(|tree| {
            engine_after(&self.path, engine, tree.latest_handoff()?, &rho_home)
        })
    }

    /// Where an agent a handoff moves the session to keeps its artifacts:
    /// the session folder's own; `None` for a session saved before sessions
    /// had folders, which has nowhere of its own to keep them.
    pub fn agent_dir(&self) -> Option<std::path::PathBuf> {
        SessionUnit::from_path(&self.path)?.agent_dir()
    }

    /// The runtime that runs this session's turns ([`SessionTree::runtime`]).
    pub fn runtime(&self) -> anyhow::Result<AgentRuntime> {
        self.with_session_tree(SessionTree::runtime)
    }

    /// The session as a handoff from Rho's loop to an agent left it, if
    /// one did.
    pub fn handed_off(&self) -> anyhow::Result<Option<HandedOff>> {
        self.with_session_tree(handed_off_in)
    }

    /// What runs the turns of the session saved under exactly `id` in
    /// `cwd`'s workspace, and how a handoff to that engine left it, read
    /// without opening it, which another process may hold; an error when
    /// nothing is saved under `id` there. Only a version 6 file may hold a
    /// handoff that moves them, so another file's header is all it reads.
    pub fn turn_engine_by_id(cwd: &Path, id: &str) -> anyhow::Result<TurnEngine> {
        let path = resolve_saved(cwd, id)?.path;
        let HeaderEngine { version, engine } = agent_identity::read_header_engine(&path)?;
        if version < ENGINE_CHANGE_VERSION {
            return Ok(TurnEngine {
                engine,
                handed_off: None,
            });
        }
        let tree = SessionTree::load(&path)?;
        let engine = engine_after(
            &path,
            engine,
            tree.latest_handoff()?,
            &rho_other_agents::paths::rho_dir()?,
        )?;
        // Only an engine a handoff moved the session to was left by it.
        let handed_off = match engine {
            Some(SessionEngine::AcpSession { .. }) => handed_off_in(&tree)?,
            Some(
                SessionEngine::Acp { .. }
                | SessionEngine::AgentSession { .. }
                | SessionEngine::Unknown,
            )
            | None => None,
        };
        Ok(TurnEngine { engine, handed_off })
    }

    /// The engine of [`Self::turn_engine_by_id`]: `None` for Rho's own loop.
    pub fn engine_by_id(cwd: &Path, id: &str) -> anyhow::Result<Option<SessionEngine>> {
        Ok(Self::turn_engine_by_id(cwd, id)?.engine)
    }

    /// Readies the header of the file `cursor` appends to, whose parsed
    /// `tree` it holds, for a node whose compaction records `facts`: one
    /// that moves the session's turns to another runtime first raises it
    /// to [`ENGINE_CHANGE_VERSION`], or [`KEPT_AGENT_VERSION`] when it keeps
    /// the session's agent there, once. The header goes first, so a
    /// crash before the node leaves a file older releases refuse without
    /// need, never one they misread.
    pub(super) fn prepare_header_for(
        &self,
        facts: Option<&StoredCompactionFacts>,
        cursor: &mut AppendCursor,
        tree: &mut SessionTree,
    ) -> anyhow::Result<()> {
        let Some(facts) = facts else {
            return Ok(());
        };
        let changes_runtime = facts
            .handoff
            .as_ref()
            .is_some_and(|handoff| handoff.from.runtime != handoff.to.runtime);
        let needed = match facts.handoff_agent {
            HandoffAgent::Runtimes => ENGINE_CHANGE_VERSION,
            HandoffAgent::Sessions => KEPT_AGENT_VERSION,
        };
        if !changes_runtime || tree.effective_format_version() >= needed {
            return Ok(());
        }
        let (mut header, rest) = self.read_for_rewrite()?;
        let SessionEntry::Session { version, .. } = &mut header else {
            anyhow::bail!("session file does not start with session metadata");
        };
        *version = needed;
        self.replace_file(cursor, &header, &rest)?;
        tree.set_version(needed);
        Ok(())
    }
}

/// The agent runtime a handoff to `runtime` moves a session's turns to;
/// `None` for Rho's loop and a runtime this rho does not know.
pub(super) fn agent_runtime(
    runtime: AgentRuntime,
) -> Option<rho_other_agents::agent_runtime::AgentRuntime> {
    use rho_other_agents::agent_runtime::AgentRuntime as Runtime;
    match Runtime::try_from(runtime) {
        Ok(
            agent @ (Runtime::ClaudeCli | Runtime::Antigravity | Runtime::Devin | Runtime::Kiro),
        ) => Some(agent),
        Ok(Runtime::Rho) | Err(_) => None,
    }
}

/// Which agent runs the turns after the handoff `node` records.
fn agent_after(node: &RestoredNode) -> HandoffAgent {
    node.compaction_facts()
        .map(|facts| facts.handoff_agent)
        .unwrap_or_default()
}

/// [`Session::handed_off`] of the session whose parsed file is `tree`.
fn handed_off_in(tree: &SessionTree) -> anyhow::Result<Option<HandedOff>> {
    if tree.effective_format_version() < ENGINE_CHANGE_VERSION {
        return Ok(None);
    }
    let Some((node, handoff)) = tree.latest_handoff_node()? else {
        return Ok(None);
    };
    let runtime = match (handoff.from.runtime, agent_runtime(handoff.to.runtime)) {
        (AgentRuntime::Rho, Some(runtime)) => runtime,
        _ => return Ok(None),
    };
    let agent = match agent_after(node) {
        HandoffAgent::Runtimes => runtime.as_str(),
        HandoffAgent::Sessions => tree.agent().ok_or_else(|| {
            anyhow::anyhow!("the session has no saved agent, which its handoff kept")
        })?,
    }
    .to_owned();
    Ok(Some(HandedOff {
        handoff: handoff.clone(),
        agent,
        earlier: display_through(tree, node.id())?,
        history: history_from_tree(tree)?,
    }))
}

/// The engine that runs the turns of the session whose file is at `path`
/// under `rho_home`, whose header records `header`, once `latest`, the
/// latest handoff on its active branch, if any, moved them.
///
/// A session a handoff moved from Rho's loop to an agent keeps the agent's
/// artifacts in its folder, as one created on the agent does, whichever it
/// was, and runs in plan mode until the agent's own settings there say
/// otherwise. That is the one move to an agent rho makes: no engine this rho
/// knows runs a session another handoff moved to one, such as one saved
/// before sessions had folders, which has nowhere of its own to keep the
/// agent's artifacts, or a single run's.
pub(super) fn engine_after(
    path: &Path,
    header: Option<SessionEngine>,
    latest: Option<&ContextHandoff>,
    rho_home: &Path,
) -> anyhow::Result<Option<SessionEngine>> {
    let Some(handoff) = latest else {
        return Ok(header);
    };
    if handoff.to.runtime == AgentRuntime::Rho {
        return Ok(None);
    }
    let agent = agent_runtime(handoff.to.runtime);
    let agent_dir = SessionUnit::from_path(path).and_then(|unit| unit.agent_dir());
    Ok(Some(
        match (handoff.from.runtime, agent, header, agent_dir) {
            (
                AgentRuntime::Rho,
                Some(_),
                None | Some(SessionEngine::AcpSession { .. } | SessionEngine::AgentSession { .. }),
                Some(agent_dir),
            ) => SessionEngine::AcpSession {
                artifacts: RunArtifacts::of(&agent_dir, rho_home)?,
                permission_mode: PermissionMode::Plan,
            },
            _ => SessionEngine::Unknown,
        },
    ))
}

#[cfg(test)]
#[path = "engine_change_tests.rs"]
mod tests;
