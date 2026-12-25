//! The draft names a supported model. Matrix replaces its transport at open,
//! so the effective provider is *not* Responses. Never silently send a normal
//! request when the daemon refuses the draft's opt-in.

use anyhow::Result;

use super::{pickers::OPENAI_KEY_ENV, DEFAULT_SIZE, SETTLE, STARTUP, STREAM};
use crate::{
    env::IsolatedHome,
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, Step},
};

pub(super) const SCENARIO: Scenario = Scenario::new(
    "persistent_reasoning",
    "Discover persistent reasoning, reset on /new, and stop if the provider cannot honor it",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-6.3-astra",
            timeout: STARTUP,
        },
        Step::TypeText("/persistent"),
        Step::WaitText {
            text: "/persistent on",
            timeout: SETTLE,
        },
        Step::AssertText("/persistent off"),
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "persistent reasoning is on",
            timeout: SETTLE,
        },
        Step::Custom(flips_from_its_config_row),
        Step::SubmitText("/new"),
        Step::WaitText {
            text: "gpt-6.3-astra · medium",
            timeout: SETTLE,
        },
        Step::AssertTextGone("persistent reasoning is on"),
        Step::SubmitText("/persistent"),
        Step::WaitText {
            text: "persistent reasoning is on",
            timeout: SETTLE,
        },
        Step::SubmitText("draft probe"),
        Step::WaitText {
            text: "could not set the session's persistent reasoning",
            timeout: STREAM,
        },
        Step::AssertTextGone("fixture response: draft probe"),
        Step::Key(Key::Ctrl('c')),
        Step::SubmitText("/persistent off"),
        Step::WaitText {
            text: "persistent reasoning is off",
            timeout: SETTLE,
        },
        Step::SubmitText("ordinary probe"),
        Step::WaitText {
            text: "fixture response: ordinary probe",
            timeout: STREAM,
        },
        Step::SubmitText("/persistent on"),
        Step::WaitText {
            text: "persistent reasoning is not available",
            timeout: SETTLE,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setup)
.with_env(OPENAI_KEY_ENV);

/// Its own flips leave the row selected, for the next one.
fn flips_from_its_config_row(harness: &mut PtyHarness) -> Result<()> {
    harness.submit_text("/config")?;
    harness.wait_for_text("Persistent reasoning (beta): on", SETTLE)?;
    harness.type_into_field("persistent")?;
    for row in [
        "Persistent reasoning (beta): off",
        "Persistent reasoning (beta): on",
    ] {
        harness.inject_key(&Key::Enter)?;
        harness.wait_for_text(row, SETTLE)?;
    }
    harness.inject_key(&Key::Esc)?;
    harness.wait_for_text_gone("Persistent reasoning (beta)", SETTLE)
}

fn setup(home: &IsolatedHome) -> Result<()> {
    std::fs::write(
        &home.config_path,
        r#"web_search.mode = "off"

[model]
provider = "openai"
model = "gpt-6.3-astra"
auth = "api-key"

[behavior]
credential_store = "file"
"#,
    )?;
    Ok(())
}
