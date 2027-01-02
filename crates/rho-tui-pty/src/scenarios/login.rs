use anyhow::Result;

use crate::{
    keys::Key,
    pty::PtySize,
    scenario::{Scenario, Step},
    PtyHarness,
};

use super::{SETTLE, STARTUP};

fn assert_claude_code_absent_from_login_groups(harness: &mut PtyHarness) -> Result<()> {
    // Type a claude filter so only matching groups remain; Claude Code must not
    // surface as its own top-level group.
    harness.type_into_field("claude")?;
    let screen = harness.screen().contents();
    let lower = screen.to_ascii_lowercase();
    if lower.contains("claude code")
        || lower.contains("claude-code")
        || lower.contains("(agent runtime)")
    {
        anyhow::bail!(
            "claude code belongs under Anthropic methods, not top-level login groups:\n{screen}"
        );
    }
    // Clear the filter before the SpaceXSI step.
    for _ in 0.."claude".len() {
        harness.inject_key(&Key::Backspace)?;
    }
    Ok(())
}

pub(super) const LOGIN_PROVIDER_GROUPS_STEPS: &[Step] = &[
    Step::Phase("open_group_picker"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("/login"),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    // Overlay height caps visible rows; assert on-screen labels, then filter
    // for providers that sit below the fold.
    Step::AssertText("OpenAI"),
    Step::AssertText("Anthropic"),
    Step::AssertText("Moonshot AI"),
    Step::Custom(assert_claude_code_absent_from_login_groups),
    // Antigravity is an agent runtime nested under Google, not a top-level
    // row; searching for it still lands on the owning group.
    Step::TypeIntoField("antigravity"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Select Google login method",
        timeout: SETTLE,
    },
    Step::AssertText("Antigravity (agent runtime)"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::Phase("open_openai_methods"),
    Step::SubmitText("/login"),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::TypeIntoField("OpenAI"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Select OpenAI login method",
        timeout: SETTLE,
    },
    Step::AssertText("API key"),
    Step::AssertText("ChatGPT account"),
    Step::AssertText("Esc back"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::AssertText("Esc cancel"),
    Step::Phase("close_group_picker"),
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::Phase("open_anthropic_methods"),
    Step::SubmitText("/login"),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::TypeIntoField("Anthropic"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Select Anthropic login method",
        timeout: SETTLE,
    },
    Step::AssertText("API key"),
    Step::AssertText("Claude Code (agent runtime)"),
    // Claude Code carries the detail pane; select it so ownership copy is visible.
    Step::Key(Key::Down),
    Step::WaitText {
        text: "not Anthropic API billing",
        timeout: SETTLE,
    },
    Step::AssertText("Uses Claude Code through"),
    // The pane ends the detail with an ellipsis at the default width.
    Step::AssertText("Claude Code manages"),
    // Choose the API key deliberately after browsing methods, not by default selection.
    Step::TypeIntoField("API key"),
    Step::WaitText {
        text: "API key",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Paste a key from your Anthropic Console.",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Select Anthropic login method",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];

pub(super) const LOGIN_CUSTOM_PROVIDER_STEPS: &[Step] = &[
    Step::Phase("open_custom_form"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("/login"),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::TypeIntoField("custom"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Add custom server",
        timeout: SETTLE,
    },
    Step::AssertText("http://127.0.0.1:8000/v1"),
    Step::AssertText("Chat Completions"),
    // A rejected name must keep what was typed instead of clearing the field.
    Step::TypeIntoField("openai"),
    Step::Key(Key::Down),
    Step::Key(Key::Down),
    Step::Key(Key::Down),
    Step::Key(Key::Down),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Rho already uses that name. Choose another.",
        timeout: SETTLE,
    },
    Step::AssertText("openai"),
    // The rejected field has the focus.
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::TypeIntoField("vllm"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::ExitCommand,
];

const LOGIN_OAUTH_FLOW_CHOICE_STEPS: &[Step] = &[
    Step::Phase("open_typed_codex"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::SubmitText("/login openai-codex"),
    Step::WaitText {
        text: "Select Codex login flow",
        timeout: SETTLE,
    },
    Step::AssertText("Browser"),
    Step::AssertText("Device code"),
    Step::Phase("filter_login_flow"),
    Step::TypeIntoField("dev"),
    Step::Key(Key::Tab),
    Step::WaitText {
        text: "> Device code",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitTextGone {
        text: "Select Codex login flow",
        timeout: SETTLE,
    },
    Step::Phase("open_nested_codex"),
    Step::SubmitText("/login"),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::TypeIntoField("OpenAI"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Select OpenAI login method",
        timeout: SETTLE,
    },
    Step::TypeIntoField("OAuth"),
    Step::WaitText {
        text: "OAuth",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Select Codex login flow",
        timeout: SETTLE,
    },
    Step::AssertText("Esc back"),
    Step::AssertText("Browser"),
    Step::AssertText("Device code"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Select OpenAI login method",
        timeout: SETTLE,
    },
    Step::AssertText("> OAuth"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::ExitCommand,
];

pub(super) const LOGIN_OAUTH_FLOW_CHOICE_SCENARIO: Scenario = Scenario::new(
    "login_oauth_flow_choice",
    "Choose browser or device-code for dual-grant OAuth even with a browser",
    PtySize {
        rows: 28,
        cols: 100,
    },
    LOGIN_OAUTH_FLOW_CHOICE_STEPS,
    /*smoke*/ true,
);
