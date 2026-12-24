//! Kiro (`kiro-cli acp`) as an external runtime.
//!
//! Runs speak ACP v1 to Kiro's V3 agent through the generic `acp_runtime`,
//! started by the person's own `kiro-cli` with their own sign-in. No part of
//! this has run against real Kiro yet, so the runtime is a preview; what it
//! relies on comes from Kiro's documentation and from other clients'
//! recordings, named where each fact is used:
//! - The V3 agent has no fence of its own rho can rely on, so each run sends
//!   an agent of rho's with the tools and permission rules its mode allows,
//!   selects it, and checks that it is on before the first prompt
//!   ([`fence`], [`policy`]).
//! - Hooks on the person's machine can approve a tool call before rho hears
//!   of it, so the modes that fence start Kiro with the workspace untrusted,
//!   where Kiro runs none ([`executable`]).
//! - Kiro's asks name less than they ask for, so rho puts each together
//!   before a person sees it ([`asked`]).
//! - Kiro takes a message into a running turn, and reports credits and
//!   context use, in ways of its own ([`session_news`]).
//! - Sign-in belongs to `kiro-cli` (`kiro-cli login`, behind `/login kiro`),
//!   and only Kiro's own refusal stops a run ([`auth`]).

mod asked;
pub(crate) mod auth;
pub(crate) mod executable;
pub(crate) mod fence;
pub(crate) mod models;
pub(crate) mod policy;
pub(crate) mod session;
mod session_news;
mod watch;

use agent_client_protocol::v1::schema::Meta;
use serde_json::Value;

use crate::cli_runtime::status_sink::RuntimeLabel;

/// Why a Kiro definition takes no tools list.
pub(crate) const NO_TOOLS_LIST: &str =
    "runtime: kiro takes no tools list: the permission mode decides which of Kiro's tools run";

/// Source token, error prefix, and [`RuntimeLabel::program`].
pub(crate) const KIRO_LABEL_NAME: &str = "kiro";

/// Starting activity and program name for the shared artifact sink.
pub(crate) const KIRO_LABEL: RuntimeLabel = RuntimeLabel {
    starting_activity: "starting kiro",
    program: KIRO_LABEL_NAME,
    // The ACP sessionId is protocol metadata; Rho offers no resume command.
    resume_command: None,
    session_label: "kiro session",
    cost_label: "kiro cost",
};

/// What Kiro says under `key` in an ACP `_meta`.
fn kiro_meta<'a>(meta: Option<&'a Meta>, key: &str) -> Option<&'a Value> {
    meta?.get("kiro")?.get(key)
}
