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

use super::SessionRuntime;
use crate::{
    agent::AgentCatalog,
    app::{
        active_prompt::ActivePrompt,
        agent_binding::{AgentRole, BoundAgent},
        tools_prompt::untemplated_prompt,
    },
    diagnostics::RuntimeDiagnostics,
    prompt::{agent_instructions, ModelPromptTemplate, PromptSource, PromptSourceKind},
    session::{tree::NodeId, Session as StoredSession, SessionOrigin},
    tools::advisor::AdvisorSessionStore,
};
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::prompt_policy::PromptPolicy;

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
    #[error("its agent now extends rho's prompt, which this session runs without")]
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
            agent: std::mem::replace(self.agent, agent),
            template: std::mem::replace(self.template, template),
            prompt: self.prompt.clone(),
        };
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
                tracing::warn!(target: "rho_coding_agent::app::session_runtime::instructions",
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
    /// Call once the point it goes on from is saved ([`Self::saved_start`]),
    /// so a return there finds the old ones.
    pub(super) async fn prepare_instructions(&mut self) -> NextInstructions {
        let next = self.next_instructions().await;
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

    async fn next_instructions(&mut self) -> NextInstructions {
        match self.follows_its_agent() {
            Ok(true) => {}
            Ok(false) => return NextInstructions::Keep,
            Err(_) => return NextInstructions::Unavailable(Unavailable::Unreadable),
        }
        let (cwd, trust) = (self.storage.cwd().to_path_buf(), self.project_trust());
        let id = self.agent.id().clone();
        // It reads files, maybe slow ones, which a daemon's other sessions
        // must not wait for.
        let current = tokio::task::spawn_blocking(move || {
            let catalog = AgentCatalog::discover(&cwd, trust).ok()?;
            Some(catalog.find(id.as_str()).ok()?.definition.clone())
        })
        .await
        .ok()
        .flatten();
        let Some(mut current) = current else {
            return NextInstructions::Unavailable(Unavailable::NoDefinition);
        };
        // As it was opened.
        if let Some(bot) = self.bot() {
            current.prompt = bot.agent_prompt(current.prompt);
        }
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
    /// session the daemon hosts, run at its root by the agent it was opened
    /// as, whose prompt renders them.
    fn follows_its_agent(&self) -> anyhow::Result<bool> {
        // `/agent:` binds even the same agent as a delegated one.
        if self.agent.role() != AgentRole::DaemonRoot || self.build.launch.left_out.system_prompt {
            return Ok(false);
        }
        let Some(stored) = self.storage.file() else {
            return Ok(true);
        };
        // The daemon opens these too, for a person to read or go on in.
        Ok(!matches!(
            stored.origin()?,
            Some(SessionOrigin::Subagent | SessionOrigin::WorkflowNode)
        ))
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
        let created_with = match there {
            Some(_) => None,
            None => stored
                .stored_agent_identity()?
                .and_then(|agent| agent.prompt),
        };
        // A header from before it kept them leaves them to the saved prompt,
        // and one that holds none to the session's, as a reopen does.
        let instructions = there.or(created_with).or_else(|| {
            agent_instructions::of(saved_prompt, &[])
                .map(|text| PromptPolicy::Extend(text.to_owned()))
        });
        let Some(instructions) = instructions else {
            return Ok(None);
        };
        if instructions == *self.agent.prompt() {
            return Ok(None);
        }
        Ok(Some(self.instructions_with(&instructions).unwrap_or_else(
            // Without a template to render them, since the session replaced
            // rho's prompt in between: as they were rendered then. It keeps
            // the prompt as it stands until a reopen builds the template.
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

#[cfg(test)]
#[path = "instructions_tests.rs"]
mod tests;
