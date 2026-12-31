//! The instructions rho gives an agent that runs a daemon session on
//! another runtime (Claude Code, Antigravity, Devin, Kiro): its session
//! definition's own text, then, for an agent of rho's, which tools stand in
//! for those it names, then how to write for rho's clients, then how to use
//! the tools rho serves it, if any, then the worktree of rho's it works in,
//! then the directories the session added, then the AGENTS.md files the agent
//! does not read itself, then the skills it does not find itself.
//!
//! The agent keeps its own system prompt and tools, so rho's base prompt,
//! per-model prompt files and the guidance for tools rho does not serve it
//! stay out.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use super::{
    mcp_context::without_close_tag,
    project_instructions::{
        agent_instruction_paths, agents_md_header, push_added_dirs, InstructionFiles,
        UnreadInstructions,
    },
    push_context_file, push_delegation_guidance, skill_listing, ScriptOnlyTools,
    AGENT_OR_SESSION_GUIDANCE, RENDERING_GUIDANCE,
};
use crate::{
    agent::ClaudeNames,
    skills::{Skill, SkillSource},
    tools::{sdk_registry::IdleDelivery, ui::notation_note},
};
use rho_other_agents::acp_runtime::agent_tools::McpToolNaming;

/// Whether the agent's runtime reads the project's AGENTS.md files itself.
/// The user's `~/.rho/AGENTS.md` is rho's, which no runtime reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProjectInstructionFiles {
    /// The agent reads them: rho leaves them out.
    ReadByAgent,
    /// rho puts them in its instructions.
    FromRho,
}

/// Which skills the agent's runtime finds itself, which rho then leaves
/// out of the skills it lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SkillFiles {
    /// It reads the `.agents/skills` folders of the user's home and the
    /// project (agy): rho lists only the others, its built-in skills, its
    /// plugins' and those in `~/.rho/skills`, which its served `skill` tool
    /// loads.
    LooseReadByAgent,
    /// It reads none of rho's (Claude Code): rho lists every skill it
    /// finds.
    FromRho,
}

/// What a `questionnaire` call of the agent's does until its answer comes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestionWait {
    /// It waits for the answer, which it returns.
    Held,
    /// It returns at once, the question passed up to the session that
    /// started this one, and the answer comes as a message (see
    /// `app::self_questions`).
    PassedUp,
}

/// The tools of rho's a run serves the agent
/// ([`rho_other_agents::acp_runtime::agent_tools`]), for the instructions on using
/// them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServedToolGuide {
    /// The tools the agent is declared, by rho's names for them.
    pub tools: Vec<String>,
    /// Those it reaches only through `codemode`, the user's MCP servers and
    /// OpenAPI sources among them.
    pub script_only: ScriptOnlyTools,
    /// The skills rho finds for the session, which the `skill` tool loads.
    pub skills: Vec<Skill>,
    /// Whether a question the agent asks holds its call.
    pub questions: QuestionWait,
    /// How the results of the work they start reach the agent once its turn
    /// ended: whether the daemon wakes the session for them.
    pub idle: IdleDelivery,
    /// How the agent names them.
    pub naming: McpToolNaming,
    /// Claude's own tool in place of each of rho's that has one, for an
    /// agent whose definition names rho's tools.
    pub claude_names: Option<ClaudeNames>,
    /// The tools the definition lists that the session can't have.
    pub left_out: Vec<String>,
}

impl ServedToolGuide {
    fn serves(&self, name: &str) -> bool {
        self.tools.iter().any(|tool| tool == name)
    }
}

/// How the agent reaches rho's tools, those `served`, and how their calls
/// run, a question's as [`QuestionWait`] says; the instructions follow it
/// with how the results of the background work they start reach it
/// ([`IdleDelivery::clause`]).
fn served_tools(served: &ServedToolGuide) -> String {
    let naming = served.naming;
    let asks = match served.questions {
        QuestionWait::PassedUp if !served.serves("questionnaire") => "an approval a call needs goes to the person through rho, and the call waits for the answer.".to_owned(),
        QuestionWait::Held => "an approval a call needs, or a question a tool asks, goes to the person through rho, and the call waits for the answer.".to_owned(),
        QuestionWait::PassedUp => format!(
            "an approval a call needs goes to the person through rho, and the call waits for the answer. A question you ask with `{}` goes to the session that started you, or up to the person, and the call returns at once: its answer comes as a message in a later turn.",
            naming.name_of("questionnaire"),
        ),
    };
    format!(
        "
# rho's tools

rho serves you tools of its own through the MCP server `rho`, which lists them as `{}`, such as `{}`. Each call runs in this rho session under its permission mode: {asks}

Work you start with them in the background, such as a `process` task, an `agent` run or a `workflow` run, outlives your turn, and its result comes as a message saying it is rho's background results. ",
        naming.name_of("<name>"),
        naming.name_of("questionnaire"),
    )
}

/// Which tool to use for each of rho's names the agent's definition, written
/// for rho's loop, may use: `claude`'s own, those `served`, or either.
fn tool_names(claude: &ClaudeNames, served: &ServedToolGuide) -> String {
    let mut names: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (rho, claude) in claude {
        names.entry(rho).or_default().push(format!("`{claude}`"));
    }
    for tool in &served.tools {
        let name = format!("`{}`", served.naming.name_of(tool));
        names.entry(tool).or_default().push(name);
    }
    let mut text =
        "\n# Tool names in this session\n\nThe instructions above use rho's names for tools."
            .to_owned();
    if !served.left_out.is_empty() {
        text.push_str(&format!(
            " This session doesn't have these: `{}`.",
            served.left_out.join("`, `")
        ));
    }
    if !names.is_empty() {
        let named = if served.left_out.is_empty() {
            "them"
        } else {
            "the others"
        };
        text.push_str(&format!(" Use these for {named}:\n"));
    }
    text.push('\n');
    for (rho, here) in names {
        text.push_str(&format!("- `{rho}`: {}\n", here.join(" or ")));
    }
    if !served.script_only.built_ins.is_empty() {
        text.push_str("\nThose under \"More tools\" below keep rho's names, inside a script.\n");
    }
    if served.serves("sessions") {
        text.push_str(&format!(
            "\n`{}` has no `quiet_handoff` action in this session: use `prompt`, then end your turn in one line.\n",
            served.naming.name_of("sessions")
        ));
    }
    text
}

/// What `ui` does for an agent that runs a daemon session on another
/// runtime: what the tool's description tells a Rho session, and how the person's
/// actions reach it: through a call that waits, or, for one taken after the
/// call returned, as a background result. The agent reads the Express
/// notation from a call ([`notation_note`]).
fn ui_tool(naming: McpToolNaming) -> String {
    let tool = naming.name_of("ui");
    let notation = notation_note(&tool);
    format!(
        "
# User interface

`{tool}` shows the person a form, a choice or a result card in rho's transcript. With `wait: true` it returns what they do on it. An action taken after a call returned reaches you later, as a background result naming the surface. Write the call's `express` block in A2UI Express. {notation}
"
    )
}

/// How to use `served`, the tools of rho's a run serves its agent.
fn push_served_tools(text: &mut String, served: &ServedToolGuide) {
    text.push_str(&served_tools(served));
    text.push_str(served.idle.clause());
    text.push('\n');
    if served.serves("ui") {
        text.push_str(&ui_tool(served.naming));
    }
    if served.serves("agent") {
        push_delegation_guidance(text);
        if served.serves("sessions") {
            text.push_str(AGENT_OR_SESSION_GUIDANCE);
        }
    }
    let naming = served.naming;
    text.push_str(&served.script_only.context(|tool| naming.name_of(tool)));
}

/// What the agent of a delegated run in `cwd`, written for its runtime, is
/// told of `served` after its definition: how to use the tools, and the
/// skills one of them loads, less those `skills` says it finds itself.
pub(crate) fn delegated_tool_instructions(
    served: &ServedToolGuide,
    skills: SkillFiles,
    cwd: &Path,
) -> String {
    let mut text = String::new();
    push_served_tools(&mut text, served);
    if served.serves("skill") {
        let listed = listed_skills(&served.skills, skills, cwd);
        if !listed.is_empty() {
            text.push_str(&skill_listing(&listed));
        }
    }
    text
}

/// The instructions for an agent whose session `definition` text describes,
/// working in `cwd` with `added_dirs` beside it, with `home`'s
/// `~/.rho/AGENTS.md`, served `served` of rho's tools, if any, on a runtime
/// that reads `project` and `skills` as they say; and the AGENTS.md files
/// they lack because they could not be read.
pub(crate) fn agent_session_instructions(
    definition: &str,
    cwd: &Path,
    added_dirs: &[PathBuf],
    home: Option<&Path>,
    project: ProjectInstructionFiles,
    served: Option<&ServedToolGuide>,
    skills: SkillFiles,
) -> (String, Vec<UnreadInstructions>) {
    let mut text = definition.trim_end().to_owned();
    text.push('\n');
    if let Some((claude, served)) =
        served.and_then(|served| Some((served.claude_names.as_ref()?, served)))
    {
        text.push_str(&tool_names(claude, served));
    }
    text.push_str(RENDERING_GUIDANCE);
    if let Some(served) = served {
        push_served_tools(&mut text, served);
    }
    let paths = match project {
        ProjectInstructionFiles::FromRho => agent_instruction_paths(cwd, added_dirs, home),
        ProjectInstructionFiles::ReadByAgent => {
            // It reads its own directory's files, not the added ones', nor
            // those of the folder a folder of worktrees stands for.
            let read: Vec<_> = crate::workspace::own_ancestor_dirs(cwd)
                .into_iter()
                .map(|dir| dir.join("AGENTS.md"))
                .collect();
            let global = home.map(crate::paths::user_agents_md);
            agent_instruction_paths(cwd, added_dirs, home)
                .into_iter()
                .filter(|path| Some(path) == global.as_ref() || !read.contains(path))
                .collect()
        }
    };
    if let Some(worktree) = crate::worktree::prompt_lines(cwd) {
        text.push('\n');
        text.push_str(&worktree);
    }
    push_added_dirs(&mut text, added_dirs);
    let files = InstructionFiles::load(paths);
    if !files.read.is_empty() {
        text.push_str(agents_md_header(added_dirs));
        for (path, contents) in &files.read {
            push_context_file(&mut text, "agents_instructions", path, contents);
        }
    }
    let listed: Vec<Skill> = served
        .filter(|served| served.serves("skill"))
        .map(|served| listed_skills(&served.skills, skills, cwd))
        .unwrap_or_default();
    if !listed.is_empty() {
        text.push_str(&skill_listing(&listed));
    }
    (text, files.unread)
}

/// `instructions` tagged as rho's, for a runtime that gets them in a prompt
/// rather than its system prompt. They quote text that is not Rho's, such
/// as an MCP server's, which must not end the tag and pass for the person's
/// message after it.
pub fn in_prompt(instructions: &str) -> String {
    format!(
        "<rho_instructions>\n{}\n</rho_instructions>",
        without_close_tag(instructions.trim_end(), "rho_instructions")
    )
}

/// Those of `skills` the agent in `cwd` may load that rho lists for a
/// runtime that reads `files` as it says.
fn listed_skills(skills: &[Skill], files: SkillFiles, cwd: &Path) -> Vec<Skill> {
    let own = crate::workspace::own_ancestor_dirs(cwd);
    // Of the folder a folder of worktrees stands for.
    let unread: Vec<PathBuf> = crate::workspace::project_ancestor_dirs(cwd)
        .into_iter()
        .filter(|dir| !own.contains(dir))
        .map(|dir| dir.join(".agents/skills"))
        .collect();
    skills
        .iter()
        .filter(|skill| !skill.disable_model_invocation)
        .filter(|skill| match (files, &skill.source) {
            (SkillFiles::FromRho, _) => true,
            (SkillFiles::LooseReadByAgent, SkillSource::BuiltIn) => true,
            (SkillFiles::LooseReadByAgent, SkillSource::Filesystem { owner, skill_file }) => {
                let loose =
                    |file: &Path| file.ancestors().any(|dir| dir.ends_with(".agents/skills"));
                owner.is_some()
                    // Such as those in `~/.rho/skills`, which are rho's alone.
                    || !loose(skill_file)
                    || unread.iter().any(|folder| skill_file.starts_with(folder))
            }
        })
        .cloned()
        .collect()
}

#[cfg(test)]
#[path = "agent_session_tests.rs"]
mod tests;
