//! The commands a session's prompt may run, as a host lists them in its
//! command menu: the built-ins the host runs, prompt templates, MCP
//! prompts, workflows, `$skill` mentions, and Rho agent definitions.
//! [`crate::app::session_commands`] resolves a picked one when the prompt
//! arrives; this module only lists them, and says which hosts' menus show
//! each one.

use std::path::{Path, PathBuf};

use rho_protocol as wire;

use crate::{
    agent::{AgentCapabilities, AgentRuntimeSpec, ToolCapability},
    app::{
        session_commands::{
            command_args, BuiltInCommand, CommandFiles, CommandScope, CommandSet, Hosting,
        },
        session_workflows as workflows,
    },
    commands::COMMANDS,
    config::Config,
    prompt_templates,
    skills::{
        mention::{self, SKILL_TOOL},
        Skill,
    },
    tools::workflow as workflow_tool,
    workspace::ProjectTrusts,
};

/// The commands a daemon session runs, which its menu lists too: every
/// command a session host runs, so the TUI's own commands are the only ones
/// it refuses.
pub const DAEMON_COMMANDS: CommandSet = CommandSet {
    built_ins: &[
        BuiltInCommand::Compact,
        BuiltInCommand::Handoff,
        BuiltInCommand::Init,
        BuiltInCommand::CreateAgent,
    ],
    workflows: Hosting::Runs,
    agents: Hosting::Runs,
    sessions_label: "daemon sessions",
};

/// Every command `scope`'s session can run that `commands` runs, in menu
/// order: built-ins, prompt templates, MCP prompts, workflows when the
/// session has the workflow tool, skills when it has the skill tool, and
/// Rho agent definitions. A skill is `$<name>` anywhere in a prompt, which
/// the shared resolver loads before the first model request;
/// [`crate::skills::mention`] owns the mention rule shared with the TUI.
/// Agent definitions are for orchestration tools only
/// ([`wire::CommandAudience::Orchestration`]).
pub fn available_commands(
    scope: &CommandScope<'_>,
    commands: CommandSet,
) -> Vec<wire::SessionCommand> {
    CommandMenu::of(scope, commands).list(scope.files.config)
}

/// What a session's command menu lists besides its files: the tools that
/// decide whether workflows and skills are listed, and its MCP prompts, as
/// the session's runtime had them, with where its files are found. A host
/// keeps it to list the menu again from the files while a turn holds the
/// runtime: a prompt template, skill, workflow or agent definition added
/// since then is listed, and the tools and MCP prompts stay as they were.
#[derive(Clone, Debug)]
pub struct CommandMenu {
    cwd: PathBuf,
    home: Option<PathBuf>,
    project_trust: ProjectTrusts,
    tools: MenuTools,
    mcp_prompts: Vec<wire::SessionCommand>,
    commands: CommandSet,
}

impl CommandMenu {
    /// The menu of `scope`'s session, which runs `commands`.
    pub fn of(scope: &CommandScope<'_>, commands: CommandSet) -> Self {
        let mcp_prompts = scope
            .tools
            .mcp_catalog()
            .prompts()
            .into_iter()
            .map(|prompt| {
                let description = prompt.description.as_deref().unwrap_or(prompt.label());
                slash(prompt.command_name(), description, &prompt.usage())
            })
            .collect();
        Self {
            cwd: scope.files.cwd.to_path_buf(),
            home: scope.files.home.map(Path::to_path_buf),
            project_trust: scope.files.project_trust,
            tools: MenuTools::of(|name| scope.tools.contains(name)),
            mcp_prompts,
            commands,
        }
    }

    /// The menu of a session not opened yet in `cwd`, which runs `commands`,
    /// as it lists them before its MCP servers connect: with the tools
    /// `capabilities` grants its agent, none for an agent on another
    /// runtime.
    pub fn new_session(
        cwd: &Path,
        capabilities: Option<&AgentCapabilities>,
        commands: CommandSet,
    ) -> Self {
        let has_tool = |name: &str| {
            capabilities.is_some_and(|capabilities| {
                capabilities.contains(&ToolCapability::parse(name.to_owned()))
            })
        };
        Self {
            cwd: cwd.to_path_buf(),
            home: rho_other_agents::paths::home_dir(),
            project_trust: ProjectTrusts::of_this_process(),
            tools: MenuTools::of(has_tool),
            mcp_prompts: Vec::new(),
            commands,
        }
    }

    /// The menu as its files, and the process config `config`, list it
    /// now. Reads the files, so not for a runtime thread.
    pub fn list(&self, config: &Config) -> Vec<wire::SessionCommand> {
        let files = CommandFiles {
            cwd: &self.cwd,
            home: self.home.as_deref(),
            project_trust: self.project_trust,
            config,
        };
        listed(&files, self.mcp_prompts.clone(), self.tools, self.commands)
    }
}

/// The tools whose presence decides what a menu lists.
#[derive(Clone, Copy, Debug)]
struct MenuTools {
    workflow: bool,
    skill: bool,
}

impl MenuTools {
    fn of(has_tool: impl Fn(&str) -> bool) -> Self {
        Self {
            workflow: has_tool(workflow_tool::NAME),
            skill: has_tool(SKILL_TOOL),
        }
    }
}

/// The menu of a session whose definitions `files` finds, with
/// `mcp_prompts`, and the `tools` it offers.
fn listed(
    files: &CommandFiles<'_>,
    mcp_prompts: Vec<wire::SessionCommand>,
    tools: MenuTools,
    commands: CommandSet,
) -> Vec<wire::SessionCommand> {
    let built_in = COMMANDS
        .iter()
        .filter(|spec| commands.built_in(spec.id).is_some())
        .map(|spec| slash(spec.name.to_string(), spec.description, spec.usage));
    let templates = files.templates().into_iter().map(|(name, template)| {
        let name = format!("prompt:{name}");
        let usage = prompt_templates::usage(&name, &template);
        slash(name, &prompt_templates::description(&template), &usage)
    });
    let mut listed = built_in
        .chain(templates)
        .chain(mcp_prompts)
        .collect::<Vec<_>>();
    match commands.workflows {
        Hosting::Runs if tools.workflow => listed.extend(
            workflows::command_workflows(files.cwd)
                .into_iter()
                .filter_map(|workflow| {
                    Some(slash(
                        workflow.command_name()?,
                        &workflow.command_description(),
                        &workflow.command_usage()?,
                    ))
                }),
        ),
        Hosting::Runs | Hosting::Refused => {}
    }
    if tools.skill {
        listed.extend(skill_commands(&files.skills()));
    }
    match commands.agents {
        Hosting::Runs => {
            if let Ok(catalog) = files.agent_catalog() {
                listed.extend(catalog.iter().filter_map(|entry| {
                    let definition = &entry.definition;
                    match &definition.runtime {
                        // `/agent:<id> <task>` is how orchestration tools
                        // such as T3 Code turn a fresh session into a child
                        // agent. A person's composer does not offer it,
                        // though it still runs when typed.
                        AgentRuntimeSpec::Rho { .. } => Some(wire::SessionCommand {
                            audience: wire::CommandAudience::Orchestration,
                            ..slash(
                                format!("agent:{}", definition.id),
                                &definition.description,
                                &format!("/agent:{} <task>", definition.id),
                            )
                        }),
                        AgentRuntimeSpec::ClaudeCli(_)
                        | AgentRuntimeSpec::Antigravity(_)
                        | AgentRuntimeSpec::Devin(_)
                        | AgentRuntimeSpec::Kiro(_) => None,
                    }
                }));
            }
        }
        Hosting::Refused => {}
    }
    listed
}

/// A skill command for every skill a composer can mention: T3 Code, for
/// one, reads a `$` before digits as an amount.
fn skill_commands(skills: &[Skill]) -> Vec<wire::SessionCommand> {
    skills
        .iter()
        .filter(|skill| mention::mentionable(&skill.name))
        .map(|skill| wire::SessionCommand {
            name: skill.name.clone(),
            kind: wire::CommandKind::Skill,
            description: skill.description.clone(),
            input_hint: None,
            audience: wire::CommandAudience::Everyone,
        })
        .collect()
}

/// A slash command. `usage` is `/name args`; the args become the hint.
fn slash(name: String, description: &str, usage: &str) -> wire::SessionCommand {
    let hint = command_args(usage);
    wire::SessionCommand {
        name,
        kind: wire::CommandKind::Slash,
        description: description.to_owned(),
        input_hint: (!hint.is_empty()).then(|| hint.to_owned()),
        audience: wire::CommandAudience::Everyone,
    }
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
