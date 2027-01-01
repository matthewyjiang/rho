//! Process infrastructure for external CLI agents.
//!
//! Nothing here knows which tool is being run: process supervision, executable
//! resolution, Windows shim argument encoding, bounded probes, bounded
//! stderr capture, frozen identity overlay, log tails, NDJSON line bounds,
//! status sink, stream-effect vocabulary, and payload formatting are the same
//! regardless of the agent on the other end. Tool-specific policy (which
//! program, how to map a missing binary, what the session options mean, how
//! to persist rate limits) stays with the runtime that owns the tool (Claude
//! Code, Antigravity).

pub mod after_compaction;
pub mod agent_event;
mod child;
pub mod child_termination;
mod executable;
pub(crate) mod line_decoder;
mod log_tail;
mod overrides;
pub mod parent_messages;
mod probe;
mod prompt;
pub(crate) mod signed_out;
pub mod status_sink;
mod stderr_tail;
pub mod stream_effect;
pub mod stream_format;
mod windows_shim_args;

pub use child::OwnedChild;
pub use executable::{remember_machine_path, CliExecutable, CliExecutableError};
pub(crate) use log_tail::{read_log_from, read_log_tail};
pub use overrides::{BackgroundWork, BeforeSpawn, CliSessionOverrides};
pub use probe::run_bounded_command_with_timeout;
pub use probe::PROBE_OUTPUT_CAP_BYTES;
pub(crate) use probe::{run_bounded_probe, run_bounded_probe_in};
pub use probe::{BoundedOutput, ProbeError};
pub use prompt::{CliPrompt, PromptBlock, PromptKind};
pub use stderr_tail::StderrTail;
#[cfg(all(any(test, feature = "test-support"), unix))]
pub use stderr_tail::MAX_STDERR_BYTES;
