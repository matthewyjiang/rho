//! The models Devin offers, as its sessions last showed them, kept so a
//! client can pick one before a session on Devin runs.
//!
//! Devin names its models only in a cloud session's `devin_version` select
//! option; `devin acp --model` is ignored with `--cloud` (Devin CLI
//! 3000.16.16). Every new Devin session Rho opens records the options it
//! offered before Rho set any ([`super::policy`]) in [`CACHE`]. Rho opens
//! none just to read them.

use crate::acp_runtime::seen_models::SeenModelsCache;

/// Devin's model select option id.
pub(super) const MODEL_CONFIG_ID: &str = "devin_version";

/// Where the models Devin offered are kept.
pub(crate) const CACHE: SeenModelsCache = SeenModelsCache {
    option: MODEL_CONFIG_ID,
    file: "devin-models.json",
    runtime: super::DEVIN_LABEL_NAME,
};
