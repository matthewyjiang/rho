//! Slash command palette scenarios.

use anyhow::{Context, Result};

use crate::{
    env::IsolatedHome,
    harness::PtyHarness,
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, Step},
};

use super::{SETTLE, STARTUP, STREAM};

const SIZE: PtySize = PtySize {
    rows: 28,
    cols: 100,
};

// Covers: /agents create must load the guided creator instead of opening the agents catalog.
// Owner: interactive TUI
const CREATE_AGENT_COMMAND_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("create_agent"),
    Step::SubmitText("/agents create a read-only reviewer"),
    Step::WaitText {
        text: "skill(rho-agent-creator)",
        timeout: STARTUP,
    },
    Step::ExitCommand,
];

pub(super) fn setup_read_only_agent(home: &IsolatedHome) -> Result<()> {
    let agents = home.home.join(".rho/agents");
    std::fs::create_dir_all(&agents)?;
    std::fs::write(
        agents.join("read-only-fixture.md"),
        "---\nid: read-only-fixture\ndescription: fixture agent with read-only tools\ntools: [read_file]\n---\nRead files only.\n",
    )?;
    Ok(())
}

// Covers: the creator must fail before starting when the active agent cannot
// provide the tools required by the guided workflow.
// Owner: interactive TUI
const CREATE_AGENT_MISSING_TOOLS_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("/create-agent"),
    Step::WaitText {
        text: "active agent is missing required tools",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];

// Covers: tab-completing /agents leaves the argument palette open, and a
// plain Enter must run the bare command instead of the first argument row.
// Owner: interactive TUI
const TAB_COMPLETE_ENTER_BARE_COMMAND_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("tab_complete"),
    Step::TypeText("/agents"),
    // The palette offers the command and its `/agents create` argument row.
    Step::WaitText {
        text: "/agents create",
        timeout: SETTLE,
    },
    Step::Key(Key::Tab),
    Step::Custom(wait_for_tab_completed_agents),
    Step::Phase("enter_runs_bare_command"),
    Step::Key(Key::Enter),
    // The agents catalog opens only for the bare command; `/agents create`
    // would start the guided creator turn instead.
    Step::WaitText {
        text: "session-title",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "session-title",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];

pub(super) const CREATE_AGENT_COMMAND_SCENARIO: Scenario = Scenario::new(
    "create_agent_command",
    "Start the guided agent creator without opening the agents catalog",
    SIZE,
    CREATE_AGENT_COMMAND_STEPS,
    /* smoke */ false,
);

pub(super) const CREATE_AGENT_MISSING_TOOLS_SCENARIO: Scenario = Scenario::new(
    "create_agent_missing_tools",
    "Name the tools a focused active agent needs before creation can start",
    SIZE,
    CREATE_AGENT_MISSING_TOOLS_STEPS,
    /* smoke */ false,
)
.with_setup(setup_read_only_agent)
.with_args(&["--agent", "read-only-fixture"]);

pub(super) const TAB_COMPLETE_ENTER_BARE_COMMAND_SCENARIO: Scenario = Scenario::new(
    "tab_complete_enter_bare_command",
    "Tab completion leaves Enter running the bare slash command",
    SIZE,
    TAB_COMPLETE_ENTER_BARE_COMMAND_STEPS,
    /* smoke */ false,
);

// Covers: `/agent:<id>` is for orchestration tools, so the palette neither
// suggests nor Tab-completes it, yet typed in full it still starts the agent.
// Owner: interactive TUI
const AGENT_COMMAND_UNSUGGESTED_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("not_suggested"),
    Step::TypeText("/ag"),
    // The `/agents` row and an `/agent:<id>` row would draw in one frame.
    Step::WaitText {
        text: "/agents [create]",
        timeout: SETTLE,
    },
    Step::Custom(|harness| {
        anyhow::ensure!(
            !harness.screen().contains_text("read-only-fixture"),
            "the palette suggested the orchestration-only agent command:\n{}",
            harness.screen().debug_dump()
        );
        Ok(())
    }),
    Step::Phase("not_completed"),
    Step::TypeText("ent:"),
    Step::Key(Key::Tab),
    // Had Tab completed `/agent:read-only-fixture `, the composer would
    // read the agent id twice.
    Step::TypeText("read-only-fixture inspect the notes"),
    Step::Custom(|harness| {
        super::assert_helpers::wait_for_composer(
            harness,
            "/agent:read-only-fixture inspect the notes",
        )
    }),
    Step::Phase("typed_command_runs"),
    Step::Key(Key::Enter),
    // The daemon rebinds the session to the agent and runs only the task.
    Step::WaitText {
        text: "fixture response: inspect the notes",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const AGENT_COMMAND_UNSUGGESTED_SCENARIO: Scenario = Scenario::new(
    "agent_command_unsuggested",
    "Keep /agent:<id> out of the palette and Tab, and run it when typed",
    SIZE,
    AGENT_COMMAND_UNSUGGESTED_STEPS,
    /* smoke */ false,
)
.with_setup(setup_read_only_agent);

// Covers: a submit of a template the session's command list lacks waits for
// the list to be read again: refused while no file holds it, and once a file
// written after startup does, run without a restart, the daemon expanding it
// with positional arguments (one double-quoted) in its placeholders.
// Owner: interactive TUI
const PROMPT_TEMPLATE_HOT_RELOAD_STEPS: &[Step] = &[
    Step::Phase("startup"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("refuse_missing_template"),
    Step::SubmitText("/prompt:review alpha"),
    Step::WaitText {
        text: "unknown command '/prompt:review'",
        timeout: SETTLE,
    },
    Step::Phase("write_template_after_startup"),
    Step::Custom(write_review_template),
    // The refused message stays in the composer, so clear it.
    Step::Key(Key::Ctrl('c')),
    Step::SubmitText("/prompt:review alpha \"beta gamma\""),
    Step::WaitText {
        text: "fixture response: Review beta gamma then alpha.",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const PROMPT_TEMPLATE_HOT_RELOAD_SCENARIO: Scenario = Scenario::new(
    "prompt_template_hot_reload",
    "Expand a prompt template added after startup with positional arguments",
    SIZE,
    PROMPT_TEMPLATE_HOT_RELOAD_STEPS,
    /* smoke */ false,
);

fn write_review_template(harness: &mut PtyHarness) -> Result<()> {
    let prompts = harness
        .working_directory()
        .and_then(std::path::Path::parent)
        .context("matrix workspace has no isolated home parent")?
        .join("home/.rho/prompts");
    std::fs::create_dir_all(&prompts)?;
    std::fs::write(prompts.join("review.md"), "Review $2 then $1.\n")?;
    Ok(())
}

// Covers: while a turn runs, the palette offers a template file written after
// startup, Tab defers its placeholders, and Enter with arguments queues it as
// a follow-up the daemon expands once the turn ends.
// Owner: interactive TUI
const PROMPT_TEMPLATE_DURING_TURN_STEPS: &[Step] = &[
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Custom(write_review_template),
    Step::SubmitText("fixture gated reply"),
    Step::WaitText {
        text: "reply waiting for release",
        timeout: STREAM,
    },
    Step::Phase("complete_template_during_turn"),
    Step::TypeText("/prompt:rev"),
    Step::WaitText {
        text: "/prompt:review",
        timeout: SETTLE,
    },
    Step::Key(Key::Tab),
    Step::SubmitText("alpha \"beta gamma\""),
    Step::Phase("queued_template_runs_after_turn"),
    Step::WaitText {
        text: "queued message 1",
        timeout: SETTLE,
    },
    Step::Custom(|harness| {
        super::fixture_release::release_fixture(harness, ".rho-fixture-release-reply")
    }),
    Step::WaitText {
        text: "fixture response: Review beta gamma then alpha.",
        timeout: STREAM,
    },
    Step::ExitCommand,
];

pub(super) const PROMPT_TEMPLATE_DURING_TURN_SCENARIO: Scenario = Scenario::new(
    "prompt_template_during_turn",
    "Complete a placeholder template mid-turn and queue it as a follow-up",
    SIZE,
    PROMPT_TEMPLATE_DURING_TURN_STEPS,
    /* smoke */ false,
);

fn wait_for_tab_completed_agents(harness: &mut PtyHarness) -> Result<()> {
    harness.wait_for_screen("tab completed /agents", SETTLE, |screen| {
        screen.text_before_cursor().ends_with("/agents ")
    })
}
