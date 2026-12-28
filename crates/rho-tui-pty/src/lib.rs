//! Deterministic PTY harness for Rho's interactive TUI.
//!
//! Layers:
//! - [`pty`]: spawn a binary in a pseudo-terminal, inject input, resize, drain
//! - [`screen`]: reconstruct the visible terminal via a VT parser
//! - [`svg`]: render a reconstructed screen to a static SVG proof plate
//! - [`shots`]: write a picture of each scenario phase
//! - [`harness`]: high-level waits, assertions, and failure artifacts
//! - [`scenario`]: named scripted flows over the fixture matrix
//!
//! This crate is test support only. It is not linked into the production `rho`
//! binary.

#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

pub mod artifacts;
mod daemon;
pub mod env;
pub mod fake_oauth_mcp;
pub mod harness;
pub mod keys;
mod program;
pub mod pty;
pub mod scenario;
pub mod scenarios;
pub mod screen;
pub mod shots;
pub mod svg;
pub mod timing;

#[cfg(windows)]
pub use daemon::end_process;

pub use artifacts::{ArtifactBundle, ArtifactWriter};
pub use env::{default_clean_env, HostProfile, IsolatedHome, RhoLaunchPlan};
pub use harness::{PtyHarness, WaitTimeout};
pub use keys::{encode_key, encode_paste, encode_sgr_mouse, Key, MouseButton};
pub use program::copy_program;
#[cfg(unix)]
pub use program::{process_is_running, write_program};
pub use pty::{PtyController, PtySize};
pub use scenario::{Scenario, ScenarioOutcome, ScenarioRunner, Step};
pub use scenarios::{all_scenarios, run_named, smoke_scenario_ids};
pub use screen::ScreenModel;
pub use svg::{render_screen_svg, SvgOptions, SvgPalette};
pub use timing::{TimingSample, TimingSummary};
