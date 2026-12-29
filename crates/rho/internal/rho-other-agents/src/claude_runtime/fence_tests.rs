use super::*;
use pretty_assertions::assert_eq;

fn tools(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// Everything a fence decides, for whole-value comparison.
fn shape(fence: &ClaudeFence) -> (&'static str, &'static [&'static str]) {
    (fence.session_mode(), fence.setting_sources())
}

// Covers: each Rho mode picks its Claude mode and settings; Auto / Allow edits run headless only when every tool is proven free
// for that Rho class. Specifiers, inherited Claude settings, write or process
// tools, and unknown / plugin / MCP names fail closed; Supervised refuses.
// Owner: Claude fence (permission boundary of a delegated run).
#[test]
fn rho_permission_modes_map_to_the_claude_fence() {
    let headless = || Ok(("default", &[][..]));
    let cases: Vec<(
        PermissionMode,
        Vec<String>,
        bool,
        Result<_, ClaudeFenceError>,
    )> = vec![
        (
            PermissionMode::Plan,
            tools(&["Read", "Glob"]),
            false,
            Ok(("plan", &["project"][..])),
        ),
        (
            PermissionMode::Plan,
            tools(&["mcp__server__tool"]),
            true,
            Ok(("plan", &["user", "project", "local"][..])),
        ),
        (
            PermissionMode::Bypass,
            tools(&["Read", "Bash(git status:*)"]),
            true,
            Ok(("bypassPermissions", &["user", "project", "local"][..])),
        ),
        (
            PermissionMode::Bypass,
            tools(&["FutureClaudeTool"]),
            false,
            Ok(("bypassPermissions", &["project"][..])),
        ),
        (
            PermissionMode::Auto,
            tools(&["Read", "Glob"]),
            false,
            headless(),
        ),
        (
            PermissionMode::AllowEdits,
            tools(&["Read", "Glob"]),
            false,
            headless(),
        ),
        (
            PermissionMode::Auto,
            tools(&["WebSearch", "WebFetch"]),
            false,
            headless(),
        ),
        (
            PermissionMode::AllowEdits,
            tools(&["WebSearch", "WebFetch"]),
            false,
            headless(),
        ),
        (PermissionMode::Auto, tools(&[]), false, headless()),
        (
            PermissionMode::Auto,
            tools(&["Read", "Task"]),
            false,
            headless(),
        ),
        (
            PermissionMode::Auto,
            tools(&["Bash"]),
            false,
            Err(ClaudeFenceError::Unbound),
        ),
        (
            PermissionMode::Auto,
            tools(&["Edit"]),
            false,
            Err(ClaudeFenceError::Unbound),
        ),
        (
            PermissionMode::AllowEdits,
            tools(&["Write"]),
            false,
            Err(ClaudeFenceError::Unbound),
        ),
        (
            PermissionMode::Auto,
            tools(&["NotebookEdit"]),
            false,
            Err(ClaudeFenceError::Unbound),
        ),
        (
            PermissionMode::AllowEdits,
            tools(&["PowerShell"]),
            false,
            Err(ClaudeFenceError::Unbound),
        ),
        (
            PermissionMode::Auto,
            tools(&["Read", "mcp__server__tool"]),
            false,
            Err(ClaudeFenceError::Unbound),
        ),
        (
            PermissionMode::Auto,
            tools(&["ListMcpResourcesTool"]),
            false,
            Err(ClaudeFenceError::Unbound),
        ),
        (
            PermissionMode::AllowEdits,
            tools(&["ReadMcpResourceTool"]),
            false,
            Err(ClaudeFenceError::Unbound),
        ),
        (
            PermissionMode::AllowEdits,
            tools(&["FutureClaudeTool"]),
            false,
            Err(ClaudeFenceError::Unbound),
        ),
        (
            PermissionMode::Auto,
            tools(&["Read", "Bash(git status:*)"]),
            false,
            Err(ClaudeFenceError::Unbound),
        ),
        (
            PermissionMode::AllowEdits,
            tools(&["Read", "Glob"]),
            true,
            Err(ClaudeFenceError::Unbound),
        ),
        (
            PermissionMode::Supervised,
            tools(&["Read"]),
            false,
            Err(ClaudeFenceError::SupervisedUnsupported),
        ),
    ];
    for (mode, tools, inherit, expected) in cases {
        assert_eq!(
            ClaudeFence::new(mode, &tools, inherit, Attendance::Unattended)
                .map(|fence| shape(&fence)),
            expected,
            "{mode:?} {tools:?} inherit={inherit}"
        );
    }
}

// Covers: in a run a person attends, no declared tool runs unasked, but in
// Auto; Supervised opens in Claude's `default` mode with no settings and
// puts every ask to the person; Plan loads no settings either, adds
// `ExitPlanMode`, and puts only a plan exit to them, leading to
// Supervised, whose answers an approved plan moves the fence to in the
// `default` mode; Bypass asks the person; Auto keeps rejecting.
// Owner: Claude fence (who answers Claude's asks).
#[test]
fn attended_runs_put_asks_to_the_person_by_mode() {
    use agent_client_protocol::v1::schema::{ToolCallUpdate, ToolCallUpdateFields};
    let request = |kind, input: serde_json::Value| {
        RequestPermissionRequest::new(
            "session",
            ToolCallUpdate::new(
                "call",
                ToolCallUpdateFields::new().kind(kind).raw_input(input),
            ),
            vec![],
        )
    };
    let write = request(ToolKind::Edit, serde_json::json!({"file_path": "a.rs"}));
    // As claude-agent-acp 0.114.0 sent it, with no plan in its input.
    let plan_exit = request(ToolKind::SwitchMode, serde_json::json!({}));
    let ask = |mode| {
        let mut fence = ClaudeFence::new(mode, &tools(&["Read"]), false, Attendance::Attended)
            .expect("the mode binds attended");
        let opened = (
            shape(&fence),
            fence.allows_declared_tools(),
            fence.added_tools(),
        );
        let asked = (fence.decide(&write), fence.decide(&plan_exit));
        let left = fence.leave_plan(PermissionMode::Supervised);
        (opened, asked, left, shape(&fence), fence.decide(&write))
    };
    let person = PermissionDecision::AskPerson(Asking::Tool);
    let reject = PermissionDecision::Reject;
    assert_eq!(
        [
            ask(PermissionMode::Supervised),
            ask(PermissionMode::Plan),
            ask(PermissionMode::Bypass),
            ask(PermissionMode::Auto),
        ],
        [
            (
                (("default", &[][..]), false, &[][..]),
                (person, person),
                false,
                ("default", &[][..]),
                person
            ),
            (
                (("plan", &[][..]), false, &["ExitPlanMode"][..]),
                (
                    reject,
                    PermissionDecision::AskPerson(Asking::PlanExit {
                        to: PermissionMode::Supervised
                    })
                ),
                true,
                ("default", &[][..]),
                person
            ),
            (
                (("bypassPermissions", &["project"][..]), false, &[][..]),
                (person, person),
                false,
                ("bypassPermissions", &["project"][..]),
                person
            ),
            (
                (("default", &[][..]), true, &[][..]),
                (reject, reject),
                false,
                ("default", &[][..]),
                reject
            ),
        ]
    );
}

// Covers: the built-in allowlist lists base names once and never nested
// agents; `allowedTools` keeps every declared specifier except nested agents.
// Owner: Claude fence tool lists.
#[test]
fn tool_lists_keep_specifiers_out_of_the_allowlist_and_drop_nested_agents() {
    let declared = tools(&["Read", "Bash(git *)", "Bash(ls)", "Task", "agent", "Edit"]);
    assert_eq!(
        (tool_base_names(&declared), allowed_tool_entries(&declared)),
        (
            tools(&["Read", "Bash", "Edit"]),
            tools(&["Read", "Bash(git *)", "Bash(ls)", "Edit"])
        )
    );
}

// Covers: only a bare `Task` or `Agent` declares Claude's subagent tools; a
// specifier limits them in a way Rho does not carry, so it declares nothing.
// Owner: Claude fence (delegated runs' nested agents).
#[test]
fn only_a_bare_task_or_agent_declares_nested_agents() {
    let cases: [(&[&str], bool); 4] = [
        (&["Read", "Task"], true),
        (&["Agent"], true),
        (&["Read", "Task(Explore)"], false),
        (&["Read", "Bash"], false),
    ];
    for (tools, declares) in cases {
        let tools: Vec<String> = tools.iter().map(|tool| (*tool).to_owned()).collect();
        assert_eq!(declares_nested_agents(&tools), declares, "{tools:?}");
    }
}
