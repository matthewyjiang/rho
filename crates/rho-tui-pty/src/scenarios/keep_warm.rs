//! `behavior.keep_cache_warm`: a `process start` that asked for `keep_warm`
//! holds the provider prompt cache, and the daemon pings it while the session
//! idles.

#[cfg(unix)]
use anyhow::Context;
use anyhow::Result;

#[cfg(unix)]
use super::{fixture_release::release_fixture, SETTLE, TURN_IDLE};
use super::{DEFAULT_SIZE, STARTUP, STREAM};
use crate::{
    env::IsolatedHome,
    scenario::{Scenario, Step},
};
#[cfg(unix)]
use crate::{pty::PtySize, PtyHarness};

/// The custom host's model, as the status line names it.
const MODEL: &str = "warm-model";
const PROMPT: &str = "fixture keep warm";

/// A custom host whose model has no catalog price.
fn write_config(home: &IsolatedHome, behavior: &str) -> Result<()> {
    std::fs::write(
        &home.config_path,
        format!(
            r#"web_search.mode = "off"

[model]
provider = "warm"
model = "{MODEL}"
auth = "warm-api-key"

[providers.custom.warm]
base_url = "http://127.0.0.1:9/v1"
[behavior]
credential_store = "file"
{behavior}"#
        ),
    )?;
    Ok(())
}

fn setting_off(home: &IsolatedHome) -> Result<()> {
    write_config(home, "keep_cache_warm = false\n")
}

/// Must match `HELD_COMMAND` in
/// `crates/rho-providers/src/providers/tui_fixture/keep_warm.rs`.
#[cfg(unix)]
const HELD_FIFO: &str = ".rho-fixture-keep-warm";
/// Must match `CACHE_LOST` in the same fixture.
#[cfg(unix)]
const CACHE_LOST: &str = ".rho-fixture-cache-lost";
/// Holds the seconds the daemon's keep-warm clock has been stepped by
/// (`crates/rho/src/app/daemon_host/sessions/cache_warm/clock.rs`).
#[cfg(unix)]
const CLOCK_FILE: &str = ".rho-fixture-cache-warm-clock";
/// When a ping is due after the last read of the cache: a custom host's 5 min
/// lifetime less the warmer's 30 s margin.
#[cfg(unix)]
const PING_INTERVAL_SECS: u64 = 270;

#[cfg(unix)]
fn held_process(home: &IsolatedHome) -> Result<()> {
    super::fifo::create(&home.workspace.join(HELD_FIFO))?;
    write_config(home, "")
}

/// Steps the daemon's keep-warm clock to when its `nth` ping is due.
#[cfg(unix)]
fn step_to_ping(harness: &PtyHarness, nth: u64) -> Result<()> {
    let clock = harness
        .working_directory()
        .context("pty harness has no working directory")?
        .join(CLOCK_FILE);
    let next = clock.with_extension("next");
    std::fs::write(&next, (nth * PING_INTERVAL_SECS).to_string())?;
    std::fs::rename(next, clock).context("step the keep-warm clock")
}

// Covers: a `keep_warm` process holds the cache once its turn ends, the
// daemon pings when the cache's schedule comes due with nobody typing, a
// ping that read the cache earns another, one that missed stops the warming
// with a notice, the status line counts the pings only while it warms, and
// `/info` totals what both cost.
// Owner: interactive UX (PTY)
#[cfg(unix)]
pub(super) const KEEP_WARM_PINGS_SCENARIO: Scenario = Scenario::new(
    "keep_warm_pings",
    "Ping the prompt cache while idle, stop on a miss, and total the spend",
    // Tall enough for `/info` to show its cost rows without scrolling.
    PtySize {
        rows: 60,
        ..DEFAULT_SIZE
    },
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: MODEL,
            timeout: STARTUP,
        },
        Step::Phase("start_held_process"),
        Step::SubmitText(PROMPT),
        Step::WaitText {
            text: "keep warm fixture dispatched",
            timeout: STREAM,
        },
        // The turn's last model call has read the cache by then.
        TURN_IDLE,
        // A model with no catalog price gets five pings.
        Step::WaitText {
            text: "warming cache · 0/5",
            timeout: STREAM,
        },
        Step::Phase("first_ping_reads"),
        Step::Custom(|harness| step_to_ping(harness, 1)),
        // The status line's session cost: the fixture prices only pings, at
        // $0.001 each.
        Step::WaitText {
            text: "$0.001",
            timeout: STREAM,
        },
        Step::WaitText {
            text: "warming cache · 1/5",
            timeout: STREAM,
        },
        Step::Phase("second_ping_misses"),
        // The cache is lost only now, so pings sent early, still at the first
        // step, read it and end the warming on its budget, not on a miss.
        Step::Custom(|harness| {
            release_fixture(harness, CACHE_LOST)?;
            step_to_ping(harness, 2)
        }),
        Step::WaitText {
            text: "cache warm stopped: a ping missed the prompt cache",
            timeout: STREAM,
        },
        Step::WaitTextGone {
            text: "warming cache",
            timeout: SETTLE,
        },
        Step::Phase("spend"),
        Step::SubmitText("/info"),
        Step::Custom(|harness| {
            harness.wait_for_screen("both pings' cost in /info", SETTLE, |screen| {
                screen
                    .rows_text()
                    .iter()
                    .any(|row| row.contains("Cache warm cost") && row.contains("$0.002"))
            })
        }),
        Step::Key(crate::keys::Key::Esc),
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(held_process)
.with_env(&[("RHO_TUI_TEST_CACHE_WARM_CLOCK", CLOCK_FILE)]);

// Covers: with the setting off, `process start` offers the model no
// `keep_warm`, so nothing can hold the cache.
// Owner: interactive UX (PTY)
pub(super) const KEEP_WARM_OFF_SCENARIO: Scenario = Scenario::new(
    "keep_warm_off",
    "Offer no keep_warm on process start when keep_cache_warm is off",
    DEFAULT_SIZE,
    &[
        Step::Phase("startup"),
        Step::WaitText {
            text: MODEL,
            timeout: STARTUP,
        },
        Step::Phase("start_held_process"),
        Step::SubmitText(PROMPT),
        Step::WaitText {
            text: "keep warm fixture: keep_warm not offered",
            timeout: STREAM,
        },
        Step::ExitCommand,
    ],
    /*smoke*/ false,
)
.with_setup(setting_off);
