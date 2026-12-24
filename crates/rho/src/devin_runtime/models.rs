//! The models Devin offers, as its sessions last showed them, kept so a
//! client can pick one before a session on Devin runs.
//!
//! Devin names its models only in a cloud session's `devin_version` select
//! option; `devin acp --model` is ignored with `--cloud` (Devin CLI
//! 3000.16.16). Every new Devin session Rho opens records the options it
//! offered before Rho set any ([`super::policy`]) in [`CACHE`], with its
//! other options ([`crate::runtime_options`]). Rho opens none just to read
//! them.

use crate::acp_runtime::seen_options::SeenOptionsCache;

/// Devin's model select option id.
pub(crate) const MODEL_CONFIG_ID: &str = "devin_version";

/// The options of a Devin session a person chooses, which
/// `rho/runtime/list` lists: only the VM's `platform`. Rho sets `repos`
/// itself ([`super::repos`]) and leaves `org_id` and `persona_slug` at
/// Devin's defaults; a session may still name any of them. An allowlist,
/// so an option Devin adds later stays unlisted until rho decides about
/// it.
pub(crate) const PERSON_OPTIONS: &[&str] = &["platform"];

/// Where the options Devin offered, its models among them, are kept.
pub(crate) const CACHE: SeenOptionsCache = SeenOptionsCache {
    file: "devin-options.json",
    runtime: super::DEVIN_LABEL_NAME,
};
