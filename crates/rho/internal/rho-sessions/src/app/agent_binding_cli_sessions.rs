//! The launch for a bound agent: a Rho child, or the session request for a
//! CLI runtime (Claude Code, Antigravity, Devin, Kiro) built from the bound agent
//! plus what one run launches with, including the environment it runs in
//! (#1659).

use rho_sdk::ReasoningLevel;

use super::{BoundAgent, BoundRuntime};
use crate::prompt::{
    agent_session::{
        agent_session_instructions, in_prompt, ProjectInstructionFiles, ServedToolGuide, SkillFiles,
    },
    UnreadInstructions,
};
use rho_other_agents::{
    acp_runtime::person::Attendance,
    antigravity_runtime::fence::AntigravityFence,
    claude_runtime::fence::{declares_nested_agents, ClaudeFence},
    kiro_runtime::fence::KiroFence,
    permission::PermissionMode,
    prompt_policy::PromptPolicy,
};

/// Only [`BoundAgent::into_external`] makes an [`ExternalAgent`].
const NEVER_RHO: &str = "an external agent is bound to an external runtime";

/// What one launch of a bound agent starts with besides the agent itself.
/// A CLI runtime's session request takes all of it; a Rho agent ignores it,
/// since its child run takes the same values from its launch request.
pub struct CliRunInputs {
    pub prompt: rho_other_agents::cli_runtime::CliPrompt,
    pub output_file: std::path::PathBuf,
    pub cwd: std::path::PathBuf,
    pub cancellation: rho_tools::cancellation::RunCancellation,
    pub status_tx: Option<tokio::sync::watch::Sender<rho_other_agents::subagent::RunStatus>>,
    pub started_status: Option<rho_other_agents::subagent::RunStatus>,
    /// The environment a CLI agent runs in and is found on: its session's
    /// when the run launched (#1659).
    pub environment: rho_other_agents::ambient::Ambient,
}

/// Exhaustive launch target after bind. The session task matches this instead
/// of probing Claude-then-Rho.
pub(in crate::app) enum Launch {
    Rho(BoundAgent),
    /// Boxed for `clippy::large_enum_variant`: a session request is at
    /// least 1112 bytes, a bound agent 112.
    External(Box<ExternalLaunch>),
}

impl BoundAgent {
    /// The launch for this agent: a CLI runtime's session request built
    /// from `run`, or the agent itself for a Rho child, which leaves `run`
    /// unused.
    pub(in crate::app) fn into_launch(self, run: CliRunInputs) -> Launch {
        let CliRunInputs {
            prompt,
            output_file,
            cwd,
            cancellation,
            status_tx,
            started_status,
            environment,
        } = run;
        let identity = self.artifact_identity();
        let overrides = |runtime_options| rho_other_agents::cli_runtime::CliSessionOverrides {
            runtime_options,
            ..Default::default()
        };
        match self.runtime {
            BoundRuntime::Rho { .. } => Launch::Rho(self),
            BoundRuntime::ClaudeCli {
                tools,
                // What a session serves, and whether it records subagents,
                // which the run's caller sets.
                rho_tools: _,
                inherit_claude_config,
                permission_mode,
                max_turns,
                // Both are already in `identity`.
                model: _,
                reasoning: _,
                options,
            } => Launch::External(Box::new(ExternalLaunch::ClaudeCli(
                rho_other_agents::claude_runtime::session::ClaudeSessionRequest {
                    system_prompt: self.definition.prompt.clone(),
                    identity,
                    tools,
                    inherit_claude_config,
                    permission_mode,
                    max_turns,
                    prompt,
                    output_file,
                    cwd,
                    cancellation,
                    status_tx,
                    started_status,
                    parent_messages: None,
                    rate_limit_state_path: None,
                    overrides: overrides(options),
                    // A saved parent's; the executor sets the parent's own.
                    persistence:
                        rho_other_agents::claude_runtime::session::SessionPersistence::Keep,
                    environment,
                },
            ))),
            BoundRuntime::Antigravity {
                tools,
                permission_mode,
                // Already in `identity`.
                model: _,
                // Its session's to serve.
                rho_tools: _,
                options,
            } => Launch::External(Box::new(ExternalLaunch::Antigravity(
                rho_other_agents::antigravity_runtime::session::AntigravitySessionRequest {
                    system_prompt: self.definition.prompt.clone(),
                    identity,
                    tools,
                    prompt,
                    output_file,
                    cwd,
                    permission_mode,
                    cancellation,
                    status_tx,
                    started_status,
                    parent_messages: None,
                    overrides: overrides(options),
                    environment,
                },
            ))),
            BoundRuntime::Devin {
                permission_mode,
                // Already in `identity`.
                model: _,
                options,
            } => Launch::External(Box::new(ExternalLaunch::Devin {
                system_prompt: self.definition.prompt.clone(),
                request: rho_other_agents::devin_runtime::session::DevinSessionRequest {
                    identity,
                    prompt,
                    output_file,
                    cwd,
                    permission_mode,
                    cancellation,
                    status_tx,
                    started_status,
                    parent_messages: None,
                    overrides: overrides(options),
                    environment,
                },
            })),
            BoundRuntime::Kiro {
                permission_mode,
                // Already in `identity`.
                model: _,
                options,
            } => Launch::External(Box::new(ExternalLaunch::Kiro(
                rho_other_agents::kiro_runtime::session::KiroSessionRequest {
                    system_prompt: self.definition.prompt.clone(),
                    identity,
                    prompt,
                    output_file,
                    cwd,
                    permission_mode,
                    cancellation,
                    status_tx,
                    started_status,
                    parent_messages: None,
                    overrides: overrides(options),
                    environment,
                },
            ))),
        }
    }
}

/// A bound agent on an external runtime (Claude Code, Antigravity, Devin, Kiro), which
/// runs its turns itself over ACP, and whether a person attends its runs.
/// Only [`BoundAgent::into_external`] makes one, so it never holds a Rho
/// agent.
#[derive(Clone)]
pub struct ExternalAgent {
    agent: BoundAgent,
    attendance: Attendance,
    /// The effort it takes from its session's starter
    /// ([`Self::follow_effort`]).
    starters_effort: Option<ReasoningLevel>,
}

/// One run of an [`ExternalAgent`]: its runtime's session request.
pub enum ExternalLaunch {
    ClaudeCli(rho_other_agents::claude_runtime::session::ClaudeSessionRequest),
    Antigravity(rho_other_agents::antigravity_runtime::session::AntigravitySessionRequest),
    Devin {
        /// The agent's instructions, which [`ExternalLaunch::run`] puts in
        /// the prompt: Devin takes no system prompt.
        system_prompt: PromptPolicy,
        request: rho_other_agents::devin_runtime::session::DevinSessionRequest,
    },
    Kiro(rho_other_agents::kiro_runtime::session::KiroSessionRequest),
}

impl BoundAgent {
    /// This agent as one on an external runtime, whose runs nobody attends
    /// until [`ExternalAgent::attended_as`] says otherwise, or itself back
    /// when Rho's own loop runs it, boxed for `clippy::result_large_err`.
    pub fn into_external(self) -> Result<ExternalAgent, Box<BoundAgent>> {
        match &self.runtime {
            BoundRuntime::Rho { .. } => Err(Box::new(self)),
            BoundRuntime::ClaudeCli { .. }
            | BoundRuntime::Antigravity { .. }
            | BoundRuntime::Devin { .. }
            | BoundRuntime::Kiro { .. } => {
                Ok(ExternalAgent {
                    agent: self,
                    // The safe default; a daemon session's open sets it.
                    attendance: Attendance::Unattended,
                    starters_effort: None,
                })
            }
        }
    }
}

impl ExternalAgent {
    pub fn agent(&self) -> &BoundAgent {
        &self.agent
    }

    /// The agent, whose runs `attendance` describes.
    pub fn attended_as(self, attendance: Attendance) -> Self {
        Self { attendance, ..self }
    }

    pub fn attendance(&self) -> Attendance {
        self.attendance_for(self.permission_mode())
    }

    // Claude Auto puts remaining asks to a person even in a started session.
    // Use the proposed mode for admission and the current one for each run.
    fn attendance_for(&self, mode: PermissionMode) -> Attendance {
        match (&self.agent.runtime, mode) {
            (BoundRuntime::ClaudeCli { .. }, PermissionMode::Auto) => Attendance::Attended,
            _ => self.attendance,
        }
    }

    /// The runtime the agent runs on.
    pub fn runtime(&self) -> rho_other_agents::agent_runtime::AgentRuntime {
        self.agent.runtime.runtime()
    }

    /// Whether the agent may start subagents of its runtime's own.
    pub fn starts_subagents(&self) -> bool {
        match &self.agent.runtime {
            BoundRuntime::ClaudeCli { tools, .. } => declares_nested_agents(tools),
            BoundRuntime::Antigravity { .. } | BoundRuntime::Devin { .. } => true,
            // rho's agent there leaves Kiro's out (`KiroFence::agent`).
            BoundRuntime::Kiro { .. } => false,
            BoundRuntime::Rho { .. } => unreachable!("{NEVER_RHO}"),
        }
    }

    /// The permission mode the agent's runs take: the one it was bound in,
    /// until [`Self::set_permission_mode`] changes it.
    pub fn permission_mode(&self) -> PermissionMode {
        match &self.agent.runtime {
            BoundRuntime::ClaudeCli {
                permission_mode, ..
            }
            | BoundRuntime::Antigravity {
                permission_mode, ..
            }
            | BoundRuntime::Devin {
                permission_mode, ..
            }
            | BoundRuntime::Kiro {
                permission_mode, ..
            } => *permission_mode,
            BoundRuntime::Rho { .. } => unreachable!("{NEVER_RHO}"),
        }
    }

    /// Whether the agent's runtime fences a run in `mode`, as the agent's
    /// runs are attended; why not when it refuses.
    pub fn admits(&self, mode: PermissionMode) -> anyhow::Result<()> {
        match &self.agent.runtime {
            BoundRuntime::ClaudeCli {
                tools,
                inherit_claude_config,
                ..
            } => {
                ClaudeFence::new(
                    mode,
                    tools,
                    *inherit_claude_config,
                    self.attendance_for(mode),
                )?;
            }
            BoundRuntime::Antigravity { tools, .. } => {
                AntigravityFence::new(mode, tools)?;
            }
            BoundRuntime::Devin { .. } => rho_other_agents::devin_runtime::fence::admit(mode)?,
            BoundRuntime::Kiro { .. } => {
                KiroFence::new(mode, self.attendance)?;
            }
            BoundRuntime::Rho { .. } => unreachable!("{NEVER_RHO}"),
        }
        Ok(())
    }

    /// Runs the agent's later runs in `mode`; one its runtime's fence
    /// refuses is refused, and the mode stays as it was.
    pub fn set_permission_mode(&mut self, mode: PermissionMode) -> anyhow::Result<()> {
        self.admits(mode)?;
        match &mut self.agent.runtime {
            BoundRuntime::ClaudeCli {
                permission_mode, ..
            }
            | BoundRuntime::Antigravity {
                permission_mode, ..
            }
            | BoundRuntime::Devin {
                permission_mode, ..
            }
            | BoundRuntime::Kiro {
                permission_mode, ..
            } => *permission_mode = mode,
            BoundRuntime::Rho { .. } => unreachable!("{NEVER_RHO}"),
        }
        Ok(())
    }

    /// The permission modes [`Self::admits`], in [`PermissionMode::ALL`]'s
    /// order.
    pub fn permission_modes(&self) -> Vec<PermissionMode> {
        PermissionMode::ALL
            .into_iter()
            .filter(|&mode| self.admits(mode).is_ok())
            .collect()
    }

    /// Runs the agent's later runs on `model`: each run is a process of its
    /// own, which takes its model as it starts (Claude Code's
    /// `ANTHROPIC_MODEL`, Antigravity's and Kiro's `model`
    /// option, Devin's `devin_version`). The agent refuses a model it does not offer as
    /// that run starts.
    pub fn set_model(&mut self, model: String) {
        match &mut self.agent.runtime {
            BoundRuntime::ClaudeCli { model: pinned, .. }
            | BoundRuntime::Antigravity { model: pinned, .. }
            | BoundRuntime::Devin { model: pinned, .. }
            | BoundRuntime::Kiro { model: pinned, .. } => *pinned = Some(model),
            BoundRuntime::Rho { .. } => unreachable!("{NEVER_RHO}"),
        }
    }

    /// The level the agent reasons at: `None` for its runtime's default, or
    /// a runtime that takes none.
    pub fn reasoning(&self) -> Option<ReasoningLevel> {
        match &self.agent.runtime {
            BoundRuntime::ClaudeCli { reasoning, .. } => *reasoning,
            BoundRuntime::Antigravity { .. }
            | BoundRuntime::Devin { .. }
            | BoundRuntime::Kiro { .. } => None,
            BoundRuntime::Rho { .. } => unreachable!("{NEVER_RHO}"),
        }
    }

    /// Runs the agent's later runs at `effort`, that of the session that
    /// started its own. An agent that names its own level keeps it.
    pub fn follow_effort(&mut self, effort: ReasoningLevel) {
        if let BoundRuntime::ClaudeCli { reasoning, .. } = &mut self.agent.runtime {
            if reasoning.is_none() || self.starters_effort.is_some() {
                *reasoning = Some(effort);
                self.starters_effort = Some(effort);
            }
        }
    }

    /// The effort the agent took from its session's starter, if it did.
    pub fn starters_effort(&self) -> Option<ReasoningLevel> {
        self.starters_effort
    }

    /// Opens the agent's later sessions with `options`, in place of the
    /// ones it was bound with. Its agent refuses one it does not offer as
    /// that run starts.
    pub fn set_runtime_options(
        &mut self,
        options: rho_other_agents::runtime_options::RuntimeOptions,
    ) {
        match &mut self.agent.runtime {
            BoundRuntime::ClaudeCli { options: set, .. }
            | BoundRuntime::Antigravity { options: set, .. }
            | BoundRuntime::Devin { options: set, .. }
            | BoundRuntime::Kiro { options: set, .. } => *set = options,
            BoundRuntime::Rho { .. } => unreachable!("{NEVER_RHO}"),
        }
    }

    /// The options the agent opens its sessions with.
    pub fn runtime_options(&self) -> &rho_other_agents::runtime_options::RuntimeOptions {
        self.agent.runtime_options().expect(NEVER_RHO)
    }

    /// The session request of one run of the agent, built from `run`.
    pub fn launch(&self, run: CliRunInputs) -> ExternalLaunch {
        match self.agent.clone().into_launch(run) {
            Launch::External(launch) => *launch,
            Launch::Rho(_) => unreachable!("{NEVER_RHO}"),
        }
    }
}

/// What an agent's session keeps of the system prompt it started with
/// when a later run resumes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumedInstructions {
    /// It takes the run's: agy appends `_meta.antigravity.systemPrompt` on
    /// `session/resume` too, and Kiro takes its agent, prompt included, on
    /// each `session/load`.
    Refreshed,
    /// It keeps the first run's: claude-agent-acp 0.114.0 ignores a system
    /// prompt on `session/resume`, and Devin, which takes no system prompt,
    /// keeps what its first run's first prompt carried.
    KeptFromStart,
}

/// The instructions a run gives its agent, and what a resumed session
/// keeps of them.
pub struct SessionInstructions {
    pub text: String,
    pub resumed: ResumedInstructions,
    /// The AGENTS.md files `text` lacks because they could not be read.
    pub unread: Vec<UnreadInstructions>,
}

impl ExternalLaunch {
    /// Gives the run rho's instructions for a daemon session's agent
    /// ([`agent_session_instructions`]) in place of its definition's text,
    /// with how to use `served`, the tools of rho's the run serves the
    /// agent, if any. Reads the run's attendance and added
    /// directories from its overrides, so call it once they are set.
    pub fn give_session_instructions(
        &mut self,
        home: Option<&std::path::Path>,
        served: Option<&ServedToolGuide>,
    ) -> SessionInstructions {
        let added_dirs = self.overrides_mut().added_dirs.clone();
        let skills = self.skill_files();
        let (system_prompt, cwd, project, resumed) = match self {
            Self::ClaudeCli(request) => {
                let project = match request.reads_project_instructions() {
                    true => ProjectInstructionFiles::ReadByAgent,
                    false => ProjectInstructionFiles::FromRho,
                };
                let prompt = &mut request.system_prompt;
                (
                    prompt,
                    &request.cwd,
                    project,
                    ResumedInstructions::KeptFromStart,
                )
            }
            // agy reads the project's AGENTS.md itself.
            Self::Antigravity(request) => (
                &mut request.system_prompt,
                &request.cwd,
                ProjectInstructionFiles::ReadByAgent,
                ResumedInstructions::Refreshed,
            ),
            // Devin works on its own cloud VM, which has none of the
            // person's files.
            Self::Devin {
                system_prompt,
                request,
            } => (
                system_prompt,
                &request.cwd,
                ProjectInstructionFiles::FromRho,
                ResumedInstructions::KeptFromStart,
            ),
            Self::Kiro(request) => (
                &mut request.system_prompt,
                &request.cwd,
                // Kiro reads the project's AGENTS.md files itself, but not
                // in an untrusted workspace.
                match request.permission_mode {
                    PermissionMode::Bypass => ProjectInstructionFiles::ReadByAgent,
                    PermissionMode::Plan
                    | PermissionMode::Supervised
                    // Refused before a run ([`KiroFence::new`]).
                    | PermissionMode::Auto
                    | PermissionMode::AllowEdits => ProjectInstructionFiles::FromRho,
                },
                ResumedInstructions::Refreshed,
            ),
        };
        let (text, unread) = match system_prompt {
            PromptPolicy::Extend(text) => {
                let (instructions, unread) = agent_session_instructions(
                    text,
                    cwd,
                    &added_dirs,
                    home,
                    project,
                    served,
                    skills,
                );
                text.clone_from(&instructions);
                (instructions, unread)
            }
            // A definition that replaces the agent's system prompt owns all
            // of it. The session definitions extend.
            PromptPolicy::Replace(text) => (text.clone(), Vec::new()),
        };
        SessionInstructions {
            text,
            resumed,
            unread,
        }
    }

    /// Which skills the agent finds itself.
    pub(in crate::app) fn skill_files(&self) -> SkillFiles {
        match self {
            // agy reads the `.agents/skills` folders.
            Self::Antigravity(_) => SkillFiles::LooseReadByAgent,
            // Kiro's `.kiro` skills aside, which rho does not list.
            Self::ClaudeCli(_) | Self::Devin { .. } | Self::Kiro(_) => SkillFiles::FromRho,
        }
    }

    /// Whether the run resumes the agent's session.
    pub fn resumes(&mut self) -> bool {
        self.overrides_mut().resume.is_some()
    }

    /// The run's instructions, its definition's until a caller adds to them.
    pub(in crate::app) fn system_prompt_mut(&mut self) -> &mut PromptPolicy {
        match self {
            Self::ClaudeCli(request) => &mut request.system_prompt,
            Self::Antigravity(request) => &mut request.system_prompt,
            Self::Devin { system_prompt, .. } => system_prompt,
            Self::Kiro(request) => &mut request.system_prompt,
        }
    }

    /// The bound identity the run stamps onto `result.json`.
    pub(in crate::app) fn identity(&self) -> &rho_other_agents::run_artifacts::RunArtifactIdentity {
        match self {
            Self::ClaudeCli(request) => &request.identity,
            Self::Antigravity(request) => &request.identity,
            Self::Devin { request, .. } => &request.identity,
            Self::Kiro(request) => &request.identity,
        }
    }

    /// The permission mode the run takes.
    pub(in crate::app) fn permission_mode(&self) -> PermissionMode {
        match self {
            Self::ClaudeCli(request) => request.permission_mode,
            Self::Antigravity(request) => request.permission_mode,
            Self::Devin { request, .. } => request.permission_mode,
            Self::Kiro(request) => request.permission_mode,
        }
    }

    /// The environment the agent runs in and is found on.
    pub(in crate::app) fn environment(&self) -> &rho_other_agents::ambient::Ambient {
        match self {
            Self::ClaudeCli(request) => &request.environment,
            Self::Antigravity(request) => &request.environment,
            Self::Devin { request, .. } => &request.environment,
            Self::Kiro(request) => &request.environment,
        }
    }

    /// The seams the run's caller may replace.
    pub fn overrides_mut(&mut self) -> &mut rho_other_agents::cli_runtime::CliSessionOverrides {
        match self {
            Self::ClaudeCli(request) => &mut request.overrides,
            Self::Antigravity(request) => &mut request.overrides,
            Self::Devin { request, .. } => &mut request.overrides,
            Self::Kiro(request) => &mut request.overrides,
        }
    }

    /// Where the run takes messages for its turn in flight: none unless its
    /// caller sets an inbox, as a daemon session does for the results of
    /// its agent's background work.
    pub fn parent_messages_mut(
        &mut self,
    ) -> &mut Option<rho_other_agents::cli_runtime::parent_messages::ParentMessageInbox> {
        match self {
            Self::ClaudeCli(request) => &mut request.parent_messages,
            Self::Antigravity(request) => &mut request.parent_messages,
            Self::Devin { request, .. } => &mut request.parent_messages,
            Self::Kiro(request) => &mut request.parent_messages,
        }
    }

    /// The folder the run works in.
    pub(in crate::app) fn cwd(&self) -> &std::path::Path {
        match self {
            Self::ClaudeCli(request) => &request.cwd,
            Self::Antigravity(request) => &request.cwd,
            Self::Devin { request, .. } => &request.cwd,
            Self::Kiro(request) => &request.cwd,
        }
    }

    /// What stops the run.
    pub(in crate::app) fn cancellation(&self) -> &rho_tools::cancellation::RunCancellation {
        match self {
            Self::ClaudeCli(request) => &request.cancellation,
            Self::Antigravity(request) => &request.cancellation,
            Self::Devin { request, .. } => &request.cancellation,
            Self::Kiro(request) => &request.cancellation,
        }
    }

    /// Runs the agent once, to the run's end.
    pub async fn run(self) -> anyhow::Result<()> {
        match self {
            Self::ClaudeCli(request) => {
                rho_other_agents::claude_runtime::session::run_session(request).await
            }
            Self::Antigravity(request) => {
                rho_other_agents::antigravity_runtime::session::run_session(request).await
            }
            Self::Devin {
                system_prompt,
                mut request,
            } => {
                instruct_new_devin_session(&system_prompt, &mut request.overrides);
                rho_other_agents::devin_runtime::session::run_session(request).await
            }
            Self::Kiro(request) => {
                rho_other_agents::kiro_runtime::session::run_session(request).await
            }
        }
    }
}

/// Puts `instructions` ahead of the preamble a Devin run's first prompt
/// carries, either way the definition puts them, for a run that starts the
/// agent's session: a resumed session already got them, and a daemon session
/// sends them again itself when they change (`acp_instructions`).
pub(super) fn instruct_new_devin_session(
    instructions: &PromptPolicy,
    overrides: &mut rho_other_agents::cli_runtime::CliSessionOverrides,
) {
    if overrides.resume.is_some() {
        return;
    }
    let (PromptPolicy::Extend(text) | PromptPolicy::Replace(text)) = instructions;
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    overrides.prepend_preamble(in_prompt(text));
}
