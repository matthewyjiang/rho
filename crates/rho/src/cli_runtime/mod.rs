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

pub(crate) mod after_compaction;
pub(crate) mod agent_event;
mod child;
mod executable;
pub(crate) mod line_decoder;
mod log_tail;
mod overrides;
pub(crate) mod parent_messages;
mod probe;
pub(crate) mod process_tree;
mod prompt;
pub(crate) mod signed_out;
pub(crate) mod status_sink;
mod stderr_tail;
pub(crate) mod stream_effect;
pub(crate) mod stream_format;
mod windows_shim_args;

pub(crate) use child::OwnedChild;
pub(crate) use executable::{CliExecutable, CliExecutableError};
pub(crate) use log_tail::{read_log_from, read_log_tail};
pub(crate) use overrides::{BackgroundWork, BeforeSpawn, CliSessionOverrides};
pub(crate) use probe::run_bounded_command_with_timeout;
pub(crate) use probe::PROBE_OUTPUT_CAP_BYTES;
pub(crate) use probe::{run_bounded_probe, run_bounded_probe_in, BoundedOutput, ProbeError};
pub(crate) use prompt::{CliPrompt, PromptBlock, PromptKind};
pub(crate) use stderr_tail::StderrTail;
#[cfg(all(test, unix))]
pub(crate) use stderr_tail::MAX_STDERR_BYTES;
