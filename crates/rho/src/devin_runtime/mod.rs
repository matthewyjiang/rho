//! Devin Cloud (`devin acp --cloud`) as an external runtime.
//!
//! Runs speak ACP v2 to the Devin CLI's cloud relay through the generic
//! `acp_runtime`. Protocol facts, recorded 2026-12-08 against Devin CLI
//! 3000.16.16 on a Pro login:
//! - The relay takes only v2 `initialize`, answers no `authMethods` (it
//!   signs in with the CLI's own login), and advertises no MCP servers.
//! - `session/new` offers no modes and these select options: `org_id`,
//!   `repos`, `persona_slug`, `devin_version` (the model) and `platform`.
//!   A run sets only the model a person chose ([`policy`]).
//! - The agent runs every tool on its own cloud VM and asks no permission,
//!   so runs admit Bypass alone ([`fence`]).
//! - It takes no system prompt, so a run's instructions travel ahead of
//!   its first prompt ([`session`]).
//! - Sign-in belongs to the Devin CLI (`devin auth login`, behind `/login devin`) ([`auth`]).
//! - Its VM sees only what the person's workspace pushed, so a run starts
//!   only on a clean, pushed branch, which its prompt names ([`workspace`]).

pub(crate) mod auth;
pub(crate) mod executable;
pub(crate) mod fence;
pub(crate) mod models;
pub(crate) mod policy;
mod repos;
pub(crate) mod session;
mod workspace;

use crate::cli_runtime::status_sink::RuntimeLabel;

/// Why a Devin definition takes no tools list.
pub(crate) const NO_TOOLS_LIST: &str =
    "runtime: devin takes no tools list: Devin runs its own tools on its cloud VM";

/// Source token, error prefix, and [`RuntimeLabel::program`].
pub(crate) const DEVIN_LABEL_NAME: &str = "devin";

/// Starting activity and program name for the shared artifact sink.
pub(crate) const DEVIN_LABEL: RuntimeLabel = RuntimeLabel {
    starting_activity: "starting devin",
    program: DEVIN_LABEL_NAME,
    // The ACP sessionId is protocol metadata; Rho offers no resume command.
    resume_command: None,
    session_label: "devin session",
    cost_label: "devin cost",
};
