//! The automatic result is a durable wait target. Pause routing uses a long
//! deadline so slow CI cannot race input against an intermediate countdown.
//! Match the active-question marker: bare prompt text also survives in tool cards
//! after submission and would allow input before the next form opens. Its key
//! hints show once it takes keys.
use super::{DEFAULT_SIZE, STARTUP, STREAM};
use crate::{
    env::IsolatedHome,
    harness::PtyHarness,
    keys::Key,
    scenario::{Scenario, Step},
};
use anyhow::{ensure, Result};

const COUNTDOWN: &str = "Continuing with blue in ";
const PAUSE_HINT: &str = "; any key pauses";

/// The clock of the countdown line in `screen`, once the whole line has
/// rendered: the text between [`COUNTDOWN`] and [`PAUSE_HINT`].
fn countdown_clock(screen: &str) -> Option<String> {
    screen.lines().find_map(|line| {
        let (_, rest) = line.split_once(COUNTDOWN)?;
        let (clock, _) = rest.split_once(PAUSE_HINT)?;
        Some(clock.to_owned())
    })
}

/// Waits for the whole countdown line, then checks the clock that frame
/// showed for the hour-long deadline: `m:ss`, at most `60:00`.
fn assert_hour_countdown(harness: &mut PtyHarness) -> Result<()> {
    let seen = std::cell::RefCell::new(None);
    harness.wait_for_screen("the whole countdown line", STREAM, |screen| {
        let clock = countdown_clock(&screen.contents());
        let found = clock.is_some();
        *seen.borrow_mut() = clock;
        found
    })?;
    let clock = seen.into_inner();
    // `m:ss` within the hour, whatever minute a slow runner reaches it at.
    let remaining = clock
        .as_deref()
        .and_then(|clock| clock.split_once(':'))
        .filter(|(minutes, seconds)| {
            !minutes.is_empty()
                && minutes.bytes().all(|byte| byte.is_ascii_digit())
                && seconds.len() == 2
                && seconds.bytes().all(|byte| byte.is_ascii_digit())
        })
        .and_then(|(minutes, seconds)| {
            let seconds = seconds
                .parse::<u64>()
                .ok()
                .filter(|seconds| *seconds < 60)?;
            Some(minutes.parse::<u64>().ok()? * 60 + seconds)
        });
    ensure!(
        remaining.is_some_and(|seconds| (1..=3600).contains(&seconds)),
        "countdown must read m:ss within the hour before the pause hint, got {clock:?}"
    );
    Ok(())
}

fn setup(home: &IsolatedHome, seconds: u64) -> Result<()> {
    let mut config = std::fs::read_to_string(&home.config_path)?;
    config.push_str(&format!("\n[questionnaire]\ntimeout_seconds = {seconds}\n"));
    std::fs::write(&home.config_path, config)?;
    Ok(())
}

pub(super) const TIMEOUT: Scenario = Scenario::new(
    "questionnaire_timeout",
    "Time out a questionnaire and submit explicit fallback answers with distinct provenance",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText("fixture questionnaire timeout"),
        Step::WaitText {
            text: "questionnaire response observed exactly 1 time",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "\"source\":\"timeout_fallback\"",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "\"answer\":\"blue\"",
            timeout: STREAM,
        },
        Step::ExitCommand,
    ],
    true,
)
.with_setup(|home| setup(home, 1));

pub(super) const PAUSE: Scenario = Scenario::new(
    "questionnaire_timeout_pause",
    "Show the fallback and its countdown, pause it on keyboard, paste, and mouse interaction, then submit as user",
    DEFAULT_SIZE,
    &[
        Step::WaitText {
            text: "gpt-5.5",
            timeout: STARTUP,
        },
        Step::SubmitText("fixture questionnaire timeout"),
        Step::WaitText {
            text: "▸ Choose a fallback color",
            timeout: STREAM,
        },
        // The hour-long deadline keeps the countdown up until the key below.
        Step::Custom(assert_hour_countdown),
        Step::WaitText {
            text: "Continue with blue instead of the red preselection",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "Enter submit",
            timeout: STREAM,
        },
        Step::Key(Key::Down),
        Step::WaitText {
            text: "Countdown paused",
            timeout: STREAM,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "\"source\":\"user\"",
            timeout: STREAM,
        },
        Step::SubmitText("fixture questionnaire timeout"),
        Step::WaitText {
            text: "▸ Choose a fallback color",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "Enter submit",
            timeout: STREAM,
        },
        Step::Paste("green"),
        Step::WaitText {
            text: "Countdown paused",
            timeout: STREAM,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "\"answer\":\"green\"",
            timeout: STREAM,
        },
        Step::SubmitText("fixture questionnaire timeout"),
        Step::WaitText {
            text: "▸ Choose a fallback color",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "Enter submit",
            timeout: STREAM,
        },
        Step::Custom(|harness| harness.mouse_move(1, 1)),
        Step::WaitText {
            text: "Countdown paused",
            timeout: STREAM,
        },
        Step::Key(Key::Enter),
        Step::WaitText {
            text: "\"answer\":\"red\"",
            timeout: STREAM,
        },
        Step::ExitCommand,
    ],
    true,
)
.with_setup(|home| setup(home, 3600));
