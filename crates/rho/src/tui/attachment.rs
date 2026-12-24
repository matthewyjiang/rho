//! Read-only observation of subagent history and replaceable live previews.
//!
//! Journal types live in [`crate::run_artifacts`]. This module owns the attach
//! TUI and the Rho SDK event translator.

mod app;
mod chrome;
pub(crate) mod sdk_writer;
mod tool_toggle;

pub(crate) use app::{AttachInput, AttachmentApp, AttachmentDisplaySettings};
pub(crate) use chrome::ParentNotice;
pub(crate) use sdk_writer::{translate_run_event, translate_running_call, CallWaits};
