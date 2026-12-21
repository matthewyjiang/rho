//! A daemon session whose only tool sources are OpenAPI sources holds a
//! turn while they load, as one with MCP servers does.
//!
//! Each reuses an MCP startup scenario's steps: what a held turn shows, and
//! when it starts, must not depend on which kind of source still loads.

use std::fs;

use anyhow::{Context, Result};

use super::mcp::{MCP_CONNECT_RELEASE_SCENARIO, MCP_HOLD_TAKE_BACK_SCENARIO};
use crate::{env::IsolatedHome, scenario::Scenario};

pub(super) const HOLD_TAKE_BACK: Scenario = Scenario {
    id: "daemon_openapi_hold_take_back",
    description: "Hold a turn while a daemon session's only tool source, an OpenAPI spec, loads",
    setup: Some(setup_stalled_openapi),
    ..MCP_HOLD_TAKE_BACK_SCENARIO
};

pub(super) const LOAD_RELEASE: Scenario = Scenario {
    id: "daemon_openapi_load_release",
    description: "Start a daemon turn held during an OpenAPI load once the load ends",
    setup: Some(setup_stalled_openapi),
    ..MCP_CONNECT_RELEASE_SCENARIO
};

fn setup_stalled_openapi(home: &IsolatedHome) -> Result<()> {
    let addr = home.stall_listener()?;
    let existing = fs::read_to_string(&home.config_path).context("read isolated config")?;
    fs::write(
        &home.config_path,
        format!("{existing}\n[openapi.stalled]\nspec = \"http://{addr}/spec.json\"\n"),
    )
    .context("append OpenAPI source to isolated config")?;
    Ok(())
}
