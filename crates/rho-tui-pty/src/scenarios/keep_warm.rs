//! `behavior.keep_cache_warm`: a `process start` that asked for `keep_warm`
//! holds the provider prompt cache. The ping schedule runs on a real cache
//! lifetime, so it is unit-tested with a fake clock in `cache_warm_tests.rs`.

use anyhow::Result;

use super::{DEFAULT_SIZE, STARTUP, STREAM};
use crate::{
    env::IsolatedHome,
    scenario::{Scenario, Step},
};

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
