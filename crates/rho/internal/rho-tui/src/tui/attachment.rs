//! Read-only observation of subagent history and replaceable live previews.
//!
//! Journal types live in [`rho_other_agents::run_artifacts`]. This module owns the attach
//! TUI.

mod app;
mod chrome;
mod generation_rate;
mod tool_toggle;

pub(crate) use app::{AttachInput, AttachmentApp, AttachmentDisplaySettings};
pub(crate) use chrome::ParentNotice;
