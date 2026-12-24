use thiserror::Error;

mod availability;
pub(crate) mod create_agent_turn;
pub(crate) mod init_turn;
pub(crate) use availability::{CommandContext, SessionEngine};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandId {
    AddDir,
    Advisor,
    New,
    Login,
    Logout,
    Model,
    RefreshModels,
    Remember,
    Resume,
    Rewind,
    Sessions,
    Tree,
    Triggers,
    Config,
    ChildSessions,
    Context,
    Permissions,
    Info,
    Init,
    Help,
    Compact,
    Handoff,
    Copy,
    Skills,
    Theme,
    Hooks,
    Agents,
    CreateAgent,
    Attach,
    Background,
    Changelog,
    Codemode,
    Diff,
    Doctor,
    Jobs,
    PullRequest,
    Limits,
    Machines,
    Export,
    Mcp,
    Title,
    Fast,
    Persistent,
    Workflow,
    Side,
    Spend,
    Todo,
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    pub id: CommandId,
    pub name: &'static str,
    pub usage: &'static str,
    pub description: &'static str,
    pub argument_choices: &'static [CommandArgumentChoice],
}

fn agents_create_request(args: &str) -> Option<&str> {
    let mut parts = args.splitn(2, char::is_whitespace);
    let action = parts.next()?;
    action
        .eq_ignore_ascii_case("create")
        .then(|| parts.next().unwrap_or_default().trim())
}

/// User request for `/agents create` / `/create-agent` after the command token.
///
/// `expanded_args` is the text after the first slash token in the expanded
/// model input, so pasted bodies stay intact. `/agents create` still has to
/// drop the `create` sub-action; `/create-agent` does not.
pub(crate) fn create_agent_request<'a>(command_name: &str, expanded_args: &'a str) -> &'a str {
    let args = expanded_args.trim();
    if command_name.eq_ignore_ascii_case("agents") {
        agents_create_request(args).unwrap_or("")
    } else {
        args
    }
}

impl CommandSpec {
    /// A slash name that only resolves to `target`. No unique id or handler.
    const fn alias(
        name: &'static str,
        usage: &'static str,
        description: &'static str,
        target: CommandId,
    ) -> Self {
        Self {
            id: target,
            name,
            usage,
            description,
            argument_choices: &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandArgumentChoice {
    pub completion: &'static str,
    pub usage: &'static str,
    pub description: &'static str,
}

impl CommandArgumentChoice {
    /// Whether the completion leaves an argument to type, as `/mcp login `
    /// does, so Enter on it cannot submit yet.
    pub fn awaits_argument(&self) -> bool {
        self.completion.ends_with(' ')
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandInvocation {
    pub id: CommandId,
    pub name: String,
    pub raw_args: String,
    pub args: String,
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum CommandParseError {
    #[error("unknown command '/{0}'")]
    Unknown(String),
}

const REMEMBER_ARGUMENT_CHOICES: &[CommandArgumentChoice] = &[CommandArgumentChoice {
    completion: "/remember global",
    usage: "/remember global <text>",
    description: "remember an instruction for every project",
}];

const AGENTS_ARGUMENT_CHOICES: &[CommandArgumentChoice] = &[CommandArgumentChoice {
    completion: "/agents create",
    usage: "/agents create [request]",
    description: "create an agent through a guided questionnaire",
}];

/// `/mcp`'s usage, which its usage error repeats.
pub(crate) const MCP_USAGE: &str = "/mcp [reload | login <server>]";

const MCP_ARGUMENT_CHOICES: &[CommandArgumentChoice] = &[
    CommandArgumentChoice {
        completion: "/mcp reload",
        usage: "/mcp reload",
        description: "start, restart, or stop servers to match config",
    },
    CommandArgumentChoice {
        completion: "/mcp login ",
        usage: "/mcp login <server>",
        description: "sign in to a server in your browser",
    },
];

const ADVISOR_ARGUMENT_CHOICES: &[CommandArgumentChoice] = &[
    CommandArgumentChoice {
        completion: "/advisor on",
        usage: "/advisor on",
        description: "let the agent ask an advisor model for guidance",
    },
    CommandArgumentChoice {
        completion: "/advisor off",
        usage: "/advisor off",
        description: "work without advisor guidance",
    },
    CommandArgumentChoice {
        completion: "/advisor model",
        usage: "/advisor model",
        description: "choose the advisor model and its reasoning level",
    },
];

const FAST_ARGUMENT_CHOICES: &[CommandArgumentChoice] = &[
    CommandArgumentChoice {
        completion: "/fast on",
        usage: "/fast on",
        description: "enable faster responses at a higher rate",
    },
    CommandArgumentChoice {
        completion: "/fast off",
        usage: "/fast off",
        description: "use standard response speed",
    },
];

const PERSISTENT_ARGUMENT_CHOICES: &[CommandArgumentChoice] = &[
    CommandArgumentChoice {
        completion: "/persistent on",
        usage: "/persistent on",
        description: "beta: up to 24h per turn, may cost more; Codex unverified",
    },
    CommandArgumentChoice {
        completion: "/persistent off",
        usage: "/persistent off",
        description: "return to the selected reasoning effort",
    },
];

const PERMISSIONS_ARGUMENT_CHOICES: &[CommandArgumentChoice] = &[
    CommandArgumentChoice {
        completion: "/permissions bypass",
        usage: "/permissions bypass",
        description: "skip permission checks",
    },
    CommandArgumentChoice {
        completion: "/permissions auto",
        usage: "/permissions auto",
        description: "let a classifier review gated actions",
    },
    CommandArgumentChoice {
        completion: "/permissions allow_edits",
        usage: "/permissions allow_edits",
        description: "allow tracked workspace edits; ask for other gated actions",
    },
    CommandArgumentChoice {
        completion: "/permissions plan",
        usage: "/permissions plan",
        description: "investigate without writes or process execution",
    },
    CommandArgumentChoice {
        completion: "/permissions supervised",
        usage: "/permissions supervised",
        description: "ask before writes and other gated actions",
    },
];

const CODEMODE_ARGUMENT_CHOICES: &[CommandArgumentChoice] = &[
    CommandArgumentChoice {
        completion: "/codemode status",
        usage: "/codemode status",
        description: "show the current codemode mode",
    },
    CommandArgumentChoice {
        completion: "/codemode on",
        usage: "/codemode on",
        description: "declare direct tools next to codemode; use either",
    },
    CommandArgumentChoice {
        completion: "/codemode only",
        usage: "/codemode only",
        description: "hide direct tools; compose through codemode",
    },
];

const CHANGELOG_ARGUMENT_CHOICES: &[CommandArgumentChoice] = &[CommandArgumentChoice {
    completion: "/changelog latest",
    usage: "/changelog latest",
    description: "fetch notes for the latest published release",
}];

/// Commands Rho 3 removed, by name, with the notice typing one shows.
const REMOVED_COMMANDS: &[(&str, &str)] = &[
    (
        "computer",
        "/computer was removed in Rho 3 along with computer use",
    ),
    (
        "goal",
        "/goal was removed in Rho 3: state the outcome you want in the prompt instead",
    ),
];

/// The notice for `/name` when it is a command Rho 3 removed.
pub(crate) fn removed_command_notice(name: &str) -> Option<&'static str> {
    REMOVED_COMMANDS
        .iter()
        .find_map(|(removed, notice)| removed.eq_ignore_ascii_case(name).then_some(*notice))
}

// Keep alphabetical by `name` so the slash palette stays sorted as commands are added.
pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: CommandId::AddDir,
        name: "add-dir",
        usage: "/add-dir [path]",
        description: "add a directory to this session's workspace scope",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Advisor,
        name: "advisor",
        usage: "/advisor [on|off|model]",
        description: "toggle advisor mode or choose the advisor model",
        argument_choices: ADVISOR_ARGUMENT_CHOICES,
    },
    CommandSpec {
        id: CommandId::Agents,
        name: "agents",
        usage: "/agents [create]",
        description: "browse agents or create one through a guided questionnaire",
        argument_choices: AGENTS_ARGUMENT_CHOICES,
    },
    CommandSpec {
        id: CommandId::Attach,
        name: "attach",
        usage: "/attach",
        description: "attach to a subagent run or a session this one started",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Background,
        name: "background",
        usage: "/background",
        description: "show and stop this session's background work",
        argument_choices: &[],
    },
    CommandSpec::alias("btw", "/btw [prompt]", "alias for /side", CommandId::Side),
    CommandSpec {
        id: CommandId::Changelog,
        name: "changelog",
        usage: "/changelog [latest]",
        description: "show release notes for this install, or the latest published release",
        argument_choices: CHANGELOG_ARGUMENT_CHOICES,
    },
    CommandSpec {
        id: CommandId::ChildSessions,
        name: "child-sessions",
        usage: "/child-sessions",
        description: "settings for child sessions",
        argument_choices: &[],
    },
    CommandSpec::alias("clear", "/clear", "alias for /new", CommandId::New),
    CommandSpec {
        id: CommandId::Codemode,
        name: "codemode",
        usage: "/codemode [status|on|only]",
        description: "compose tools in a Starlark script; nested calls follow /permissions",
        argument_choices: CODEMODE_ARGUMENT_CHOICES,
    },
    CommandSpec {
        id: CommandId::Compact,
        name: "compact",
        usage: "/compact [instructions]",
        description: "compact older conversation context, optionally saying what to keep",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Config,
        name: "config",
        usage: "/config",
        description: "open configuration picker",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Context,
        name: "context",
        usage: "/context",
        description: "show what fills the context window, by source",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Copy,
        name: "copy",
        usage: "/copy",
        description: "choose an assistant output to copy to the clipboard",
        argument_choices: &[],
    },
    CommandSpec::alias(
        "create-agent",
        "/create-agent [request]",
        "alias for /agents create",
        CommandId::CreateAgent,
    ),
    CommandSpec {
        id: CommandId::Diff,
        name: "diff",
        usage: "/diff",
        description: "show Git status and worktree patches",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Doctor,
        name: "doctor",
        usage: "/doctor",
        description: "run local setup diagnostics",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Exit,
        name: "exit",
        usage: "/exit",
        description: "quit rho",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Export,
        name: "export",
        usage: "/export [path]",
        description: "export the session transcript (html/md/json; default ~/.rho/exports)",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Fast,
        name: "fast",
        usage: "/fast [on|off]",
        description: "toggle faster responses at a higher rate",
        argument_choices: FAST_ARGUMENT_CHOICES,
    },
    CommandSpec {
        id: CommandId::Handoff,
        name: "handoff",
        usage: "/handoff [focus]",
        description: "start over from a full summary on the current model, optionally saying what to focus on",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Help,
        name: "help",
        usage: "/help",
        description: "show keyboard shortcuts",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Hooks,
        name: "hooks",
        usage: "/hooks",
        description: "reload lifecycle hooks and show what each one will run",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Info,
        name: "info",
        usage: "/info",
        description: "show runtime, usage, and workspace details in an overlay",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Init,
        name: "init",
        usage: "/init",
        description: "survey the repository and write AGENTS.md",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Jobs,
        name: "jobs",
        usage: "/jobs",
        description: "list every session and what it is doing",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Limits,
        name: "limits",
        usage: "/limits",
        description: "show connected usage limits in an overlay",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Machines,
        name: "machines",
        usage: "/machines",
        description: "link machines and sync settings between them",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Login,
        name: "login",
        usage: "/login [provider]",
        description: "log in to a provider",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Logout,
        name: "logout",
        usage: "/logout [provider]",
        description: "delete provider credentials",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Mcp,
        name: "mcp",
        usage: MCP_USAGE,
        description: "show configured MCP servers and session load status",
        argument_choices: MCP_ARGUMENT_CHOICES,
    },
    CommandSpec {
        id: CommandId::Model,
        name: "model",
        usage: "/model [model]",
        description: "show or switch model",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::New,
        name: "new",
        usage: "/new",
        description: "start a new session",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Permissions,
        name: "permissions",
        usage: "/permissions [bypass|auto|allow_edits|plan|supervised]",
        description: "show or change the permission mode",
        argument_choices: PERMISSIONS_ARGUMENT_CHOICES,
    },
    CommandSpec {
        id: CommandId::Persistent,
        name: "persistent",
        usage: "/persistent [on|off]",
        description: "toggle persistent reasoning (beta, up to 24h per turn, may cost more)",
        argument_choices: PERSISTENT_ARGUMENT_CHOICES,
    },
    CommandSpec {
        id: CommandId::PullRequest,
        name: "pr",
        usage: "/pr [url or number]",
        description: "read, comment on, and merge the session's pull requests, or link one",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::RefreshModels,
        name: "refresh-models",
        usage: "/refresh-models",
        description: "refresh cached provider model lists and the models.dev catalog",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Remember,
        name: "remember",
        usage: "/remember [global] <text>",
        description: "append a standing instruction to AGENTS.md without a model turn",
        argument_choices: REMEMBER_ARGUMENT_CHOICES,
    },
    CommandSpec {
        id: CommandId::Resume,
        name: "resume",
        usage: "/resume [id]",
        description: "list this folder's sessions, or resume one by its id",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Rewind,
        name: "rewind",
        usage: "/rewind [turn]",
        description: "preview and restore a completed turn's workspace checkpoint",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Sessions,
        name: "sessions",
        usage: "/sessions",
        description: "list every session, in every folder",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Side,
        name: "side",
        usage: "/side [prompt]",
        description: "ask aside without changing the session",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Skills,
        name: "skills",
        usage: "/skills",
        description: "show loaded skills and descriptions",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Spend,
        name: "spend",
        usage: "/spend",
        description: "show AI spend and usage history across this machine",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Todo,
        name: "todo",
        usage: "/todo",
        description: "show the current task checklist",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Theme,
        name: "theme",
        usage: "/theme",
        description: "preview and apply a color theme",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Title,
        name: "title",
        usage: "/title <name>",
        description: "rename the current session",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Tree,
        name: "tree",
        usage: "/tree",
        description: "navigate this session's conversation tree",
        argument_choices: &[],
    },
    CommandSpec {
        id: CommandId::Triggers,
        name: "triggers",
        usage: "/triggers",
        description: "show, run, pause and delete what runs on a schedule, across projects",
        argument_choices: &[],
    },
    CommandSpec::alias("usage", "/usage", "alias for /limits", CommandId::Limits),
    CommandSpec {
        id: CommandId::Workflow,
        name: "workflow",
        usage: "/workflow",
        description: "start a workflow or check runs",
        argument_choices: &[],
    },
];

pub(crate) fn argument_choices(
    input: &str,
    cursor: usize,
    context: &CommandContext,
) -> &'static [CommandArgumentChoice] {
    let cursor_byte = input
        .char_indices()
        .nth(cursor)
        .map(|(index, _)| index)
        .unwrap_or(input.len());
    let (before_cursor, after_cursor) = input.split_at(cursor_byte);
    if !after_cursor.is_empty() {
        return &[];
    }
    let Some((command, args)) = before_cursor.split_once(char::is_whitespace) else {
        return &[];
    };
    let command = command.strip_prefix('/').unwrap_or(command);
    let Some(spec) = COMMANDS
        .iter()
        .find(|spec| spec.name.eq_ignore_ascii_case(command))
    else {
        return &[];
    };
    if args.trim().is_empty() && context.is_discoverable(spec.id) {
        spec.argument_choices
    } else {
        &[]
    }
}

pub fn command_prefix(input: &str) -> Option<&str> {
    let token_end = input
        .char_indices()
        .find_map(|(index, ch)| ch.is_whitespace().then_some(index))
        .unwrap_or(input.len());
    let prefix = input[..token_end].strip_prefix('/')?;
    if prefix.starts_with('/') {
        None
    } else {
        Some(prefix)
    }
}

pub fn matching_commands(prefix: &str) -> Vec<&'static CommandSpec> {
    let prefix = prefix
        .strip_prefix('/')
        .unwrap_or(prefix)
        .to_ascii_lowercase();
    // COMMANDS is kept alphabetical by name; filtering preserves that order.
    COMMANDS
        .iter()
        .filter(|command| command.name.starts_with(&prefix))
        .collect()
}

pub fn parse_command(input: &str) -> Result<Option<CommandInvocation>, CommandParseError> {
    // Trailing newlines are paste-burst Enter artifacts, not a multiline
    // prompt. Strip them before the newline check so `/exit\n` still quits.
    let input = input.trim_end();
    if input.contains(['\n', '\r']) {
        return Ok(None);
    }
    let Some(rest) = input.strip_prefix('/') else {
        return Ok(None);
    };
    if rest.starts_with('/') {
        return Ok(None);
    }

    let name_end = rest
        .char_indices()
        .find_map(|(index, ch)| ch.is_whitespace().then_some(index))
        .unwrap_or(rest.len());
    let name = &rest[..name_end];
    let raw_args = rest[name_end..].to_string();
    let args = raw_args.trim().to_string();

    let spec = COMMANDS
        .iter()
        .find(|command| command.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| CommandParseError::Unknown(name.to_string()))?;

    Ok(Some(canonicalize_invocation(CommandInvocation {
        id: spec.id,
        name: spec.name.to_string(),
        raw_args,
        args,
    })))
}

fn canonicalize_invocation(mut invocation: CommandInvocation) -> CommandInvocation {
    if invocation.id == CommandId::Agents {
        if let Some(request) = agents_create_request(&invocation.args) {
            invocation.id = CommandId::CreateAgent;
            invocation.args = request.to_string();
        }
    }
    invocation
}

pub fn complete_command(input: &str, cursor: usize, spec: &CommandSpec) -> (String, usize) {
    complete_command_name(input, cursor, spec.name, CommandInput::Takes)
}

/// Whether a command takes input after its name: completing one that does
/// leaves the space its input is typed after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommandInput {
    Takes,
    Bare,
}

/// `input` with its command token completed to `/name`, its arguments kept,
/// and where the cursor goes: where it was in the arguments, else after the
/// name, and after the space a command that `takes` input is typed after.
pub(crate) fn complete_command_name(
    input: &str,
    cursor: usize,
    name: &str,
    takes: CommandInput,
) -> (String, usize) {
    let token_end = first_token_end_byte(input);
    let token_len = input[..token_end].chars().count();
    let args = input[token_end..].trim_start();
    let completed = match (args.is_empty(), takes) {
        (true, CommandInput::Bare) => format!("/{name}"),
        (true, CommandInput::Takes) => format!("/{name} "),
        (false, _) => format!("/{name} {args}"),
    };
    let completed_token_len = name.chars().count() + 1;
    let new_cursor = if cursor <= token_len {
        match takes {
            CommandInput::Takes => completed_token_len + 1,
            CommandInput::Bare => completed_token_len,
        }
    } else {
        completed
            .chars()
            .count()
            .min(completed_token_len.saturating_add(cursor.saturating_sub(token_len)))
    };
    (completed, new_cursor)
}

pub(crate) fn complete_argument_choice(choice: &CommandArgumentChoice) -> (String, usize) {
    let input = choice.completion.to_string();
    let cursor = input.chars().count();
    (input, cursor)
}

fn first_token_end_byte(input: &str) -> usize {
    input
        .char_indices()
        .find_map(|(index, ch)| ch.is_whitespace().then_some(index))
        .unwrap_or(input.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: only a single leading slash on one line makes a command; anything
    // else is sent as prompt text.
    // Owner: command parser
    #[test]
    fn non_command_text_parses_as_none() {
        for input in [
            "//literal",
            " /model",
            "hello /model",
            "/model\ngpt-5.5",
            "/model\r\ngpt-5.5",
        ] {
            assert_eq!(parse_command(input).unwrap(), None, "{input:?}");
        }
        assert_eq!(command_prefix("//"), None);
        assert_eq!(command_prefix(" /model"), None);
    }

    #[test]
    fn matches_commands_by_case_insensitive_prefix() {
        let matches = matching_commands(command_prefix("/Mo").unwrap());

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].name, "model");
    }

    #[test]
    fn parses_commands_with_arguments() {
        let cases = [
            (
                "/model gpt-5.5",
                CommandId::Model,
                "model",
                " gpt-5.5",
                "gpt-5.5",
            ),
            (
                "/side what is this lock",
                CommandId::Side,
                "side",
                " what is this lock",
                "what is this lock",
            ),
            (
                "/title My Session",
                CommandId::Title,
                "title",
                " My Session",
                "My Session",
            ),
        ];
        for (input, id, name, raw_args, args) in cases {
            let invocation = parse_command(input).unwrap().unwrap();
            assert_eq!(invocation.id, id, "{input}");
            assert_eq!(invocation.name, name, "{input}");
            assert_eq!(invocation.raw_args, raw_args, "{input}");
            assert_eq!(invocation.args, args, "{input}");
        }
    }

    // Covers: a paste-burst Enter that became a trailing newline must not
    // demote `/exit` (and other slash commands) into a prompt.
    // Owner: command parser
    #[test]
    fn trailing_newline_still_parses_as_command() {
        let invocation = parse_command("/exit\n").unwrap().unwrap();
        assert_eq!(invocation.id, CommandId::Exit);
        assert_eq!(
            parse_command("/exit\r\n").unwrap().unwrap().id,
            CommandId::Exit
        );
        assert_eq!(
            parse_command("/model gpt-5.5\n").unwrap().unwrap().id,
            CommandId::Model
        );
    }

    #[test]
    fn rejects_unknown_command() {
        for input in ["/nope", "/nope\n", "/nope\r\n"] {
            assert_eq!(
                parse_command(input),
                Err(CommandParseError::Unknown("nope".into()))
            );
        }
    }

    // Covers: alias names must dispatch as their target command and stay
    // discoverable by prefix in the palette.
    // Owner: command table
    #[test]
    fn aliases_resolve_to_target_commands() {
        let cases = [
            ("/clear", CommandId::New, "clear"),
            ("/CLEAR", CommandId::New, "clear"),
            ("/usage", CommandId::Limits, "usage"),
            ("/create-agent", CommandId::CreateAgent, "create-agent"),
            ("/btw", CommandId::Side, "btw"),
            ("/BTW", CommandId::Side, "btw"),
        ];
        for (input, id, name) in cases {
            let invocation = parse_command(input).unwrap().unwrap();
            assert_eq!(invocation.id, id);
            assert_eq!(invocation.name, name);
        }

        assert!(matching_commands("cl")
            .iter()
            .any(|command| command.name == "clear"));
        assert!(matching_commands("us")
            .iter()
            .any(|command| command.name == "usage"));
        assert!(matching_commands("bt")
            .iter()
            .any(|command| command.name == "btw"));
    }

    // Covers: both documented spellings must canonicalize to CreateAgent while
    // bare /agents continues to open the catalog.
    // Owner: command parser
    #[test]
    fn canonicalizes_agent_creation_commands() {
        let cases = [
            ("/agents create", CommandId::CreateAgent, ""),
            (
                "/agents CREATE a read-only reviewer",
                CommandId::CreateAgent,
                "a read-only reviewer",
            ),
            ("/create-agent", CommandId::CreateAgent, ""),
            (
                "/create-agent a planner",
                CommandId::CreateAgent,
                "a planner",
            ),
            ("/agents", CommandId::Agents, ""),
        ];

        for (input, id, args) in cases {
            let invocation = parse_command(input).unwrap().unwrap();
            assert_eq!(invocation.id, id, "{input}");
            assert_eq!(invocation.args, args, "{input}");
        }
    }

    // Covers: the execute path must strip `create` from `/agents create`
    // while leaving `/create-agent` request text unchanged.
    // Owner: command parser
    #[test]
    fn create_agent_request_matches_both_spellings() {
        assert_eq!(
            create_agent_request("agents", "create a read-only reviewer"),
            "a read-only reviewer"
        );
        assert_eq!(create_agent_request("agents", "create"), "");
        assert_eq!(
            create_agent_request("agents", "CREATE a read-only reviewer"),
            "a read-only reviewer"
        );
        assert_eq!(
            create_agent_request("create-agent", "a planner"),
            "a planner"
        );
        assert_eq!(
            create_agent_request("create-agent", "create a planner"),
            "create a planner"
        );
        assert_eq!(create_agent_request("create-agent", ""), "");
    }

    // Covers: completing a command keeps its arguments and leaves the cursor
    // where input goes: after the name for a bare one, after a space for one
    // that takes input, and in place inside the arguments.
    // Owner: command completion
    #[test]
    fn completes_command_name_and_keeps_args() {
        let cases = [
            (
                "/m gpt-5.5",
                2,
                "model",
                CommandInput::Takes,
                ("/model gpt-5.5", 7),
            ),
            (
                "/cav",
                4,
                "skill:caveman",
                CommandInput::Bare,
                ("/skill:caveman", 14),
            ),
            (
                "/prompt:rev",
                11,
                "prompt:review",
                CommandInput::Takes,
                ("/prompt:review ", 15),
            ),
            (
                "/prompt:rev a b",
                13,
                "prompt:review",
                CommandInput::Takes,
                ("/prompt:review a b", 16),
            ),
        ];
        for (input, cursor, name, takes, (completed, completed_cursor)) in cases {
            assert_eq!(
                complete_command_name(input, cursor, name, takes),
                (completed.to_owned(), completed_cursor),
                "{input}"
            );
        }
    }
}
