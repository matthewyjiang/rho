//! First-launch setup screen, and the signed-out state a session falls back to.

use anyhow::Result;

use crate::{keys::Key, scenario::Step, IsolatedHome, PtyHarness};

use super::{SETTLE, STARTUP, STREAM};

/// Opens setup at sign-in whatever credentials are around, so the provider
/// menu is reachable on a machine that could already list models.
pub(super) const FIRST_RUN_SIGNIN_ENV: &[(&str, &str)] = &[("RHO_FIRST_RUN", "signin")];

// Covers: signing a daemon session out of its provider shows the signed-out
// header and statusline, and a prompt opens the login picker and is held.
// Owner: interactive TUI as a daemon client
#[cfg(unix)]
pub(super) const DAEMON_SIGNED_OUT_SCENARIO: super::Scenario = super::Scenario::new(
    "daemon_signed_out_setup_state",
    "Show a daemon session signed out, and route a prompt to login",
    super::DEFAULT_SIZE,
    DAEMON_SIGNED_OUT_STEPS,
    /*smoke*/ false,
)
.with_setup(setup_prompt_template);

/// [`SIGNED_OUT_SETUP_STEPS`], then a built-in the daemon runs as a prompt,
/// which is held as typed.
#[cfg(unix)]
const DAEMON_SIGNED_OUT_STEPS: &[Step] = &[
    Step::Phase("signed_in_baseline"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("sign_out"),
    Step::SubmitText("/logout openai"),
    Step::WaitText {
        text: "no longer has credentials",
        timeout: SETTLE,
    },
    Step::AssertText("not signed in"),
    Step::AssertText("/login       Sign in to a provider"),
    Step::Phase("prompt_opens_login_picker"),
    Step::SubmitText("hello"),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::AssertText("still in the composer"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "hello",
        timeout: SETTLE,
    },
    Step::Key(Key::Ctrl('c')),
    Step::Phase("template_prompt_survives"),
    Step::SubmitText("/prompt:greet with a trailing note"),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "expanded template body with a trailing note",
        timeout: SETTLE,
    },
    Step::Key(Key::Ctrl('c')),
    Step::Phase("prompt_command_is_held"),
    Step::SubmitText("/init"),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "/init",
        timeout: SETTLE,
    },
    Step::Phase("exit"),
    Step::Key(Key::Ctrl('c')),
    Step::ExitCommand,
];

/// A fresh installation: no conversation model chosen and no credential
/// store, so setup opens by itself and asks where to keep credentials.
pub(super) fn setup_without_credential_store(home: &IsolatedHome) -> Result<()> {
    std::fs::write(&home.config_path, "web_search.mode = \"off\"\n")?;
    Ok(())
}

/// A config that never chose a conversation model, as one written before
/// rho stopped choosing one does.
pub(super) fn setup_without_model(home: &IsolatedHome) -> Result<()> {
    std::fs::write(
        &home.config_path,
        "web_search.mode = \"off\"\n\n[behavior]\ncredential_store = \"file\"\n",
    )?;
    Ok(())
}

/// Give the workspace a prompt template, so the signed-out scenario can submit
/// a prompt that the composer clears while it expands.
pub(super) fn setup_prompt_template(home: &IsolatedHome) -> Result<()> {
    let prompts = home.workspace.join(".rho").join("prompts");
    std::fs::create_dir_all(&prompts)?;
    std::fs::write(prompts.join("greet.md"), "expanded template body")?;
    Ok(())
}

/// Setup owns the whole screen, so nothing a session draws may show through.
fn assert_session_chrome_hidden(harness: &mut PtyHarness) -> Result<()> {
    let screen = harness.screen().contents();
    for chrome in ["Type a message", "shift+tab", "Bypass ·", "Auto ·"] {
        if screen.contains(chrome) {
            anyhow::bail!("setup screen leaked session chrome {chrome:?}:\n{screen}");
        }
    }
    Ok(())
}

// Covers: choosing a credential store must not lose login navigation or exit setup.
// Owner: interactive setup and login lifecycle.
pub(super) const FIRST_RUN_SETUP_STEPS: &[Step] = &[
    Step::Phase("setup_opens_on_sign_in"),
    Step::WaitText {
        text: "Welcome",
        timeout: STARTUP,
    },
    Step::AssertText("Sign in to a provider"),
    Step::AssertText("Choose a model"),
    // The daemon lists the providers once setup is on the screen.
    Step::WaitText {
        text: "Esc skip setup",
        timeout: SETTLE,
    },
    Step::Custom(assert_session_chrome_hidden),
    // The provider menu is the step's whole point, so it must list providers
    // to choose between rather than the one this scenario happens to filter to.
    Step::Phase("provider_menu"),
    Step::AssertText("Select provider to login"),
    Step::AssertText("Anthropic"),
    Step::AssertText("GitHub Copilot"),
    Step::Phase("sign_in"),
    Step::TypeIntoField("openai"),
    Step::WaitText {
        text: "OpenAI",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Select OpenAI login method",
        timeout: SETTLE,
    },
    Step::TypeIntoField("OAuth"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Local file",
        timeout: SETTLE,
    },
    Step::Phase("cancel_store_choice"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Select OpenAI login method",
        timeout: SETTLE,
    },
    Step::AssertText("> OAuth"),
    Step::Custom(assert_session_chrome_hidden),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Local file",
        timeout: SETTLE,
    },
    Step::Key(Key::Char('f')),
    Step::WaitText {
        text: "Select Codex login flow",
        timeout: SETTLE,
    },
    Step::Phase("back_out_after_store_choice"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Select OpenAI login method",
        timeout: SETTLE,
    },
    Step::AssertText("> OAuth"),
    Step::Custom(assert_session_chrome_hidden),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::AssertText("> openai"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Select OpenAI login method",
        timeout: SETTLE,
    },
    Step::TypeIntoField("API key"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Paste a key from the OpenAI API platform.",
        timeout: SETTLE,
    },
    Step::TypeText("sk-fixture-key"),
    Step::Key(Key::Enter),
    // The matrix blocks external discovery, so the key can't be checked.
    // Leave it unsaved, and pick a provider with a static catalog.
    Step::Phase("choose_another_provider_after_failed_discovery"),
    Step::WaitText {
        text: "Rho couldn't load a model list",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Select OpenAI login method",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::Custom(assert_session_chrome_hidden),
    // Clear the search it was opened with.
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::Key(Key::Backspace),
    Step::TypeIntoField("xai"),
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Select SpaceXSI login method",
        timeout: SETTLE,
    },
    Step::Key(Key::Enter),
    Step::WaitText {
        text: "Save and connect",
        timeout: SETTLE,
    },
    Step::TypeText("fixture-key"),
    Step::Key(Key::Enter),
    Step::Phase("choose_model"),
    Step::WaitText {
        text: "Choose a model from",
        timeout: SETTLE,
    },
    Step::TypeIntoField("xai"),
    Step::Key(Key::Enter),
    Step::Phase("hand_off_to_session"),
    Step::WaitText {
        text: "Type a message",
        timeout: STARTUP,
    },
    Step::AssertText("shift+tab"),
    // The config named no model before setup, so this turn runs on the one
    // setup just chose.
    Step::Phase("prompt_on_chosen_model"),
    Step::SubmitText("fixture stream"),
    Step::WaitText {
        text: "assistant stream part one",
        timeout: STREAM,
    },
    Step::Phase("exit"),
    Step::ExitCommand,
];

// Covers: a decision-only provider is available to /login, not chat setup.
// Owner: interactive setup and login lifecycle.
pub(super) const FIRST_RUN_DECISION_HOST_STEPS: &[Step] = &[
    Step::Phase("setup_offers_only_chat_providers"),
    Step::WaitText {
        text: "Select provider to login",
        timeout: STARTUP,
    },
    Step::TypeIntoField("typesafe"),
    Step::WaitText {
        text: "no matches",
        timeout: SETTLE,
    },
    Step::AssertTextGone("TypeSafe"),
    Step::Custom(assert_session_chrome_hidden),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Type a message",
        timeout: STARTUP,
    },
    Step::Phase("general_login_still_offers_decision_providers"),
    Step::SubmitText("/login"),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::TypeIntoField("typesafe"),
    Step::WaitText {
        text: "TypeSafe",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Type a message",
        timeout: SETTLE,
    },
    Step::ExitCommand,
];

// Covers: a config with no conversation model opens setup by itself, and
// Esc leaves it for a session, so a user who does not want to sign in yet
// is never stuck; a prompt there says to choose a model rather than run on
// one nobody chose.
// Owner: interactive setup and startup.
pub(super) const FIRST_RUN_SKIP_STEPS: &[Step] = &[
    Step::Phase("setup_opens"),
    Step::WaitText {
        text: "Esc skip setup",
        timeout: STARTUP,
    },
    Step::Custom(assert_session_chrome_hidden),
    // A narrow pane keeps the welcome, the steps, and the picker readable.
    Step::Phase("narrow_pane"),
    Step::Resize { rows: 24, cols: 60 },
    // Each text was on the screen before the resize too, so each is waited
    // for: the redraw may not have reached it yet.
    Step::WaitText {
        text: "Sign in to a provider",
        timeout: SETTLE,
    },
    Step::WaitText {
        text: "Choose a model",
        timeout: SETTLE,
    },
    Step::WaitText {
        text: "Esc skip setup",
        timeout: SETTLE,
    },
    Step::Phase("skip"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "Type a message",
        timeout: STARTUP,
    },
    Step::AssertText("shift+tab"),
    Step::Phase("prompt_without_model"),
    Step::SubmitText("hello"),
    Step::WaitText {
        text: "no model is set up",
        timeout: SETTLE,
    },
    // The prompt comes back to the composer.
    Step::Key(Key::Ctrl('c')),
    Step::Phase("exit"),
    Step::ExitCommand,
];

pub(super) const SIGNED_OUT_SETUP_STEPS: &[Step] = &[
    Step::Phase("signed_in_baseline"),
    Step::WaitText {
        text: "gpt-5.5",
        timeout: STARTUP,
    },
    Step::Phase("sign_out"),
    Step::SubmitText("/logout openai"),
    Step::WaitText {
        text: "no longer has credentials",
        timeout: SETTLE,
    },
    // The statusline names the gap instead of a model the session cannot reach,
    // and the header hints lead with the command that fixes it.
    Step::AssertText("not signed in"),
    Step::AssertText("/login       Sign in to a provider"),
    Step::Phase("prompt_opens_login_picker"),
    Step::SubmitText("hello"),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::AssertText("OpenAI"),
    Step::AssertText("still in the composer"),
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "hello",
        timeout: SETTLE,
    },
    Step::Key(Key::Ctrl('c')),
    // A template command clears the composer while it expands, so the expanded
    // prompt must be written back rather than lost with the text that made it.
    Step::Phase("template_prompt_survives"),
    Step::SubmitText("/prompt:greet with a trailing note"),
    Step::WaitText {
        text: "Select provider to login",
        timeout: SETTLE,
    },
    Step::Key(Key::Esc),
    Step::WaitText {
        text: "expanded template body with a trailing note",
        timeout: SETTLE,
    },
    Step::Phase("exit"),
    // Clear the held prompt so /exit is read as a command, not as a suffix.
    Step::Key(Key::Ctrl('c')),
    Step::ExitCommand,
];
