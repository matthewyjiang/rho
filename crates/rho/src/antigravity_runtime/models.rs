//! The models agy offers, as its sessions last showed them, kept so a
//! client can pick one before a session on Antigravity runs.
//!
//! agy names its models only in a session's `model` select option: `agy
//! models` lists effort-suffixed ids (`gemini-4-neon-high`) the option does
//! not take (`gemini-4-neon`), and takes 6.5 s (agy 1.5.21). Every new agy
//! session Rho opens, by any Rho process, records the options it offered
//! before Rho set any ([`super::policy`]) in [`CACHE`], and [`probe`] opens
//! one for them without a run, 0.06 s to initialize and 0.8 s to open (agy
//! 1.5.21).

use std::time::Duration;

use super::policy::AntigravityAcpPolicy;
use crate::{
    acp_runtime::{config_probe::probe_session_config, seen_options::SeenOptionsCache},
    antigravity_runtime::tools::AntigravityTool,
    permission::PermissionMode,
    prompt_policy::PromptPolicy,
    session_environment::Ambient,
};

/// agy's model select option id.
pub(crate) const MODEL_CONFIG_ID: &str = "model";

/// Where the options agy offered, its models among them, are kept.
pub(crate) const CACHE: SeenOptionsCache = SeenOptionsCache {
    file: "antigravity-options.json",
    runtime: super::ANTIGRAVITY_LABEL_NAME,
};

/// The whole probe, spawn to exit: 0.84 s measured (agy 1.5.21), and the
/// models.dev fetch a full refresh waits for alongside it has 5 s, so a
/// stalled agy never holds the refresh longer than that fetch can.
const PROBE_BUDGET: Duration = Duration::from_secs(5);

/// Opens an agy session in `environment`, without a run, whose policy
/// records the models it offers in [`CACHE`]. agy may keep the empty
/// session among its own.
pub(crate) async fn probe(environment: &Ambient) -> Result<(), String> {
    let dir = tempfile::Builder::new()
        .prefix("rho-agy-probe-")
        .tempdir()
        .map_err(|error| format!("antigravity: could not make a probe directory: {error}"))?;
    // The narrowest fence, for an agent file that only reads; the session
    // is never prompted, so its mode is never set.
    let mut policy = AntigravityAcpPolicy::new(
        /*model*/ None,
        vec![AntigravityTool::ReadFile],
        PermissionMode::Plan,
        dir.path().to_path_buf(),
        // A session never prompted needs no instructions.
        PromptPolicy::Extend(String::new()),
    );
    crate::acp_runtime::AcpAgentPolicy::prepare(&mut policy, dir.path())?;
    tokio::time::timeout(PROBE_BUDGET, probe_session_config(policy, environment))
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "antigravity: the model probe exceeded its budget of {} s",
                PROBE_BUDGET.as_secs()
            ))
        })
}
