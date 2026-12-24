//! Moving a session to its agent's current instructions as its conversation
//! is compacted, so a session that outlives an edit of its agent, or a rho
//! release, does not keep the old ones for good.
//!
//! Before a turn, `/compact` or a handoff, [`SessionRuntime::prepare_instructions`]
//! looks the agent up as a new session would. When its text changed, the
//! session's compactors get the system prompt that renders it, and lead what
//! they compact to with it (see [`NextSystemPrompt`]); the session's file
//! gets it too, to record the move on the compaction's own node (see
//! `session/instructions.rs`). Once a compaction committed, the runtime
//! takes the instructions up ([`InstructionSwitch::compacted`]). The
//! committed conversation alone says whether the session moved: nothing
//! else is kept of it.
//!
//! Only the agent's text moves. Its tools, model and runtime are those the
//! session was bound with, and the rest of the prompt stays byte for byte.
//! A session keeps its text when no person's agent runs it at its root: a
//! subagent, a workflow node, or a session `/agent:` rebound.
//!
//! [`NextSystemPrompt`]: crate::app::next_system_prompt::NextSystemPrompt

use rho_sdk::{model::Message, SessionSnapshot, SystemPrompt};

use super::{SessionRole, SessionRuntime};
use crate::{
    agent::{AgentCatalog, AgentRuntime, PromptPolicy},
    app::{
        active_prompt::ActivePrompt, agent_binding::BoundAgent, tools_prompt::untemplated_prompt,
    },
    diagnostics::RuntimeDiagnostics,
    prompt::{agent_instructions, ModelPromptTemplate, PromptSource, PromptSourceKind},
    session::{tree::NodeId, Session as StoredSession, SessionOrigin},
    tools::advisor::AdvisorSessionStore,
};

/// What the session's next compaction does to its instructions.
#[derive(Default)]
pub(super) enum NextInstructions {
    /// It keeps them: they are its agent's current ones, or not its to follow.
    #[default]
    Keep,
    /// It keeps them for want of others it can take.
    Unavailable(Unavailable),
    /// It moves the session to these.
    Move(Box<Instructions>),
}

/// Why a session cannot take its agent's current instructions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum Unavailable {
    #[error("its agent is gone, invalid, or in a project that is not trusted")]
    NoDefinition,
    #[error("its agent now runs on another runtime")]
    OtherRuntime,
    #[error("its agent now extends rho's prompt, which this session was opened without")]
    NoTemplate,
    #[error("its file could not be read")]
    Unreadable,
}

/// Instructions a session runs on: its agent with them, and the prompt that
/// renders them.
pub(super) struct Instructions {
    agent: BoundAgent,
    template: Option<ModelPromptTemplate>,
    prompt: ActivePrompt,
}

/// Where a runtime keeps the [`Instructions`] it runs on, borrowed apart
/// from the rest of it, which a turn holds while it runs.
pub(super) struct Running<'a> {
    pub(super) agent: &'a mut BoundAgent,
    /// The agent the session launched as, of which `agent` stays a copy.
    pub(super) launch: &'a mut BoundAgent,
    pub(super) template: &'a mut Option<ModelPromptTemplate>,
    pub(super) prompt: &'a mut ActivePrompt,
    pub(super) diagnostics: &'a RuntimeDiagnostics,
    pub(super) advisor: Option<&'a AdvisorSessionStore>,
}

impl Running<'_> {
    /// Runs the session on `next`, returning what it ran on.
    fn replace(&mut self, next: Instructions) -> Instructions {
        let Instructions {
            agent,
            template,
            prompt,
        } = next;
        let previous = Instructions {
            agent: std::mem::replace(self.agent, agent.clone()),
            template: std::mem::replace(self.template, template),
            prompt: self.prompt.clone(),
        };
        *self.launch = agent;
        self.prompt.adopt(prompt, self.diagnostics, self.advisor);
        previous
    }
}

/// Takes up a session's next instructions once a compaction committed them.
pub(super) struct InstructionSwitch<'a> {
    pub(super) next: &'a mut NextInstructions,
    pub(super) running: Running<'a>,
}

impl InstructionSwitch<'_> {
    /// Told that a compaction left `history`; whether it moved the session.
    pub(super) fn compacted(&mut self, history: &[Message]) -> bool {
        match std::mem::take(self.next) {
            NextInstructions::Keep => false,
            NextInstructions::Unavailable(reason) => {
                tracing::warn!(
                    agent = %self.running.agent.id(),
                    %reason,
                    "a compaction kept the session's instructions"
                );
                false
            }
            NextInstructions::Move(next) => {
                let moved = matches!(
                    (history.first(), &next.prompt.system),
                    (Some(Message::System(led_by)), SystemPrompt::Custom(prompt)) if led_by == prompt
                );
                if moved {
                    self.running.replace(*next);
                } else {
                    *self.next = NextInstructions::Move(next);
                }
                moved
            }
        }
    }
}

impl SessionRuntime {
    /// Looks up what the session's next compaction does to its instructions
    /// and readies its compactors and its file for it. Never fails: a
    /// session that cannot take its agent's current ones compacts on its own.
    pub(super) fn prepare_instructions(&self) -> NextInstructions {
        let next = self.next_instructions();
        let prompt = match &next {
            NextInstructions::Move(next) => match &next.prompt.system {
                SystemPrompt::Custom(prompt) => Some((next.agent.prompt(), prompt)),
                _ => None,
            },
            NextInstructions::Keep | NextInstructions::Unavailable(_) => None,
        };
        self.built
            .next_prompt
            .set(prompt.map(|(_, prompt)| prompt.clone()));
        if let (Some((instructions, prompt)), Some(stored)) = (prompt, self.storage.file()) {
            stored.prepare_instructions(instructions.clone(), prompt.clone());
        }
        next
    }

    /// Has the session's next compaction keep its instructions: the
    /// conversation leaves its agent.
    pub(super) fn keep_instructions(&self) -> NextInstructions {
        self.built.next_prompt.set(None);
        NextInstructions::Keep
    }

    fn next_instructions(&self) -> NextInstructions {
        match self.follows_its_agent() {
            Ok(true) => {}
            Ok(false) => return NextInstructions::Keep,
            Err(_) => return NextInstructions::Unavailable(Unavailable::Unreadable),
        }
        let catalog = AgentCatalog::discover(self.storage.cwd(), self.project_trust());
        let current = catalog
            .as_ref()
            .ok()
            .and_then(|catalog| catalog.find(self.agent.id().as_str()).ok());
        let Some(current) = current else {
            return NextInstructions::Unavailable(Unavailable::NoDefinition);
        };
        let current = &current.definition;
        if current.runtime.runtime() != AgentRuntime::Rho {
            return NextInstructions::Unavailable(Unavailable::OtherRuntime);
        }
        if current.prompt == *self.agent.prompt() {
            return NextInstructions::Keep;
        }
        match self.instructions_with(&current.prompt) {
            // A host's prompt can stand in for the agent's.
            Some(next) if next.prompt.system == self.built.prompt.system => NextInstructions::Keep,
            Some(next) => NextInstructions::Move(Box::new(next)),
            None => NextInstructions::Unavailable(Unavailable::NoTemplate),
        }
    }

    /// Whether the session's instructions are its agent's to change: a
    /// session the daemon hosts, run at its root by the agent it launched
    /// as, whose prompt renders them, with a saved point before the
    /// compaction for a return to the old ones.
    fn follows_its_agent(&self) -> anyhow::Result<bool> {
        match self.build.run.role {
            SessionRole::Daemon => {}
            SessionRole::Interactive
            | SessionRole::Run
            | SessionRole::Subagent { .. }
            | SessionRole::WorkflowNode => return Ok(false),
        }
        if self.build.launch.left_out.system_prompt
            || !self.agent.is_copy_of(&self.build.launch.agent)
        {
            return Ok(false);
        }
        let Some(stored) = self.storage.file() else {
            return Ok(match self.storage.persistence() {
                crate::session::SessionPersistence::Ephemeral => true,
                crate::session::SessionPersistence::Saved => false,
            });
        };
        // The daemon opens these too, for a person to read or go on in.
        if let Some(SessionOrigin::Subagent | SessionOrigin::WorkflowNode) = stored.origin()? {
            return Ok(false);
        }
        stored.with_session_tree(|tree| Ok(tree.active_leaf_id().is_some()))
    }

    /// The session's prompt and agent with `instructions` in place of its
    /// own; `None` for ones that extend rho's prompt in a session without it.
    fn instructions_with(&self, instructions: &PromptPolicy) -> Option<Instructions> {
        let launch = &self.build.launch;
        let (template, prompt) = match (self.agent.prompt(), instructions) {
            (PromptPolicy::Extend(_), PromptPolicy::Extend(text)) => {
                let prompt = self.built.prompt.with_agent_instructions(text)?;
                let mut template = self.built.prompt_template.clone()?;
                template.set_agent_instructions(text);
                (Some(template), prompt)
            }
            (_, PromptPolicy::Replace(text)) => {
                let host = launch.host_prompt.as_ref();
                let prompt = untemplated_prompt(Some(text), host, launch.prompt_suffix);
                (None, prompt)
            }
            (PromptPolicy::Replace(_), PromptPolicy::Extend(_)) => return None,
        };
        Some(Instructions {
            agent: self.agent.with_prompt(instructions.clone()),
            template,
            prompt,
        })
    }

    /// Takes `next` up if the session's conversation, as committed, moved to
    /// it; whether it did. Call once a compaction may have committed.
    pub(super) fn adopt_instructions(&mut self, next: &mut NextInstructions) -> bool {
        let history = self.built.session.history();
        InstructionSwitch {
            next,
            running: self.running_instructions(),
        }
        .compacted(&history)
    }

    fn running_instructions(&mut self) -> Running<'_> {
        Running {
            agent: &mut self.agent,
            launch: &mut self.build.launch.agent,
            template: &mut self.built.prompt_template,
            prompt: &mut self.built.prompt,
            diagnostics: &self.built.diagnostics,
            advisor: self.built.tools.advisor(),
        }
    }

    /// Runs the session on `next`, for a conversation that had them,
    /// returning what it ran on.
    pub(super) fn replace_instructions(&mut self, next: Instructions) -> Instructions {
        self.running_instructions().replace(next)
    }

    /// What the conversation at `node` of the session's tree in `stored`,
    /// saved as `conversation`, ran on; `None` when the session runs on it.
    pub(super) fn instructions_at(
        &self,
        stored: &StoredSession,
        node: &NodeId,
        conversation: &SessionSnapshot,
    ) -> anyhow::Result<Option<Instructions>> {
        let (there, here) = stored.with_session_tree(|tree| {
            Ok((
                tree.instructions_at(node)?.cloned(),
                tree.active_instructions()?.cloned(),
            ))
        })?;
        if there == here {
            return Ok(None);
        }
        let saved_prompt = match conversation.history().first() {
            Some(Message::System(text)) => text.as_str(),
            _ => "",
        };
        let instructions = match there {
            Some(moved_to) => moved_to,
            None => match stored
                .stored_agent_identity()?
                .and_then(|agent| agent.prompt)
            {
                Some(created_with) => created_with,
                // A header from before they were kept in it.
                None => rendered_in(saved_prompt, self.agent.prompt()),
            },
        };
        if instructions == *self.agent.prompt() {
            return Ok(None);
        }
        Ok(Some(self.instructions_with(&instructions).unwrap_or_else(
            // Without a template to render them, as they were rendered then.
            || Instructions {
                agent: self.agent.with_prompt(instructions),
                template: None,
                prompt: ActivePrompt::new(
                    SystemPrompt::Custom(saved_prompt.to_owned()),
                    /*loaded*/ None,
                    vec![PromptSource {
                        kind: PromptSourceKind::Base,
                        path: None,
                        bytes: saved_prompt.len(),
                    }],
                ),
            },
        )))
    }
}

/// The instructions `system`, a prompt saved before `current` replaced
/// them, holds. One with no section for them had none, or replaced rho's
/// prompt whole.
fn rendered_in(system: &str, current: &PromptPolicy) -> PromptPolicy {
    match (agent_instructions::of(system, &[]), current) {
        (Some(text), _) => PromptPolicy::Extend(text.to_owned()),
        (None, PromptPolicy::Extend(_)) => PromptPolicy::Extend(String::new()),
        (None, PromptPolicy::Replace(_)) => PromptPolicy::Replace(system.to_owned()),
    }
}

#[cfg(test)]
#[path = "instructions_tests.rs"]
mod tests;
