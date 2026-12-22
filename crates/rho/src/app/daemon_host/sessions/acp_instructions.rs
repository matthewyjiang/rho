//! The instructions rho gives the agent that runs a daemon session on
//! another runtime, each turn: its session definition's text, how to write
//! for rho's clients, how to use the tools of rho's the turn serves it, and
//! the AGENTS.md files and skills it does not find itself
//! ([`crate::prompt::agent_session`]).
//!
//! A runtime that takes a resumed session's system prompt anew (agy) gets
//! them as each run's system prompt. One that keeps the system prompt the
//! session started with (Claude Code) gets them as its first run's, and the
//! session's folder keeps what it got ([`INSTRUCTIONS_FILE`]): a later turn
//! whose instructions differ, because an AGENTS.md file or rho changed,
//! sends them ahead of its prompt, which clients show as the person wrote
//! it. One that takes no system prompt (Devin) gets them ahead of its first
//! run's prompt instead, and later turns as Claude Code's do.
//!
//! An agent that compacts its own conversation keeps a summary of it, which
//! may drop what a prompt told it. So the run sends the instructions again
//! after a compaction, unless they are the ones the session started with
//! ([`STARTED_WITH_FILE`]), which the runtime keeps. Where the run's caller
//! asks, it also has the agent read the files they name again. What a turn
//! ended before sending, the next turn's prompt carries
//! ([`AfterCompaction`]).

use std::path::Path;

use crate::{
    app::agent_binding::{ExternalLaunch, ResumedInstructions, SessionInstructions},
    cli_runtime::after_compaction::AfterCompaction,
    prompt::agent_session::ServedToolGuide,
};

/// The instructions the agent's session last got, kept in the session's
/// folder for a runtime that keeps the first ones.
const INSTRUCTIONS_FILE: &str = "instructions.md";

/// The instructions the agent's session started with, kept beside them. A
/// session without the file may have got its instructions in a prompt.
const STARTED_WITH_FILE: &str = "instructions-started-with.md";

/// Marks that the agent compacted its conversation and has yet to hear what
/// the run tells it then.
const COMPACTED_FILE: &str = "compacted";

/// Gives `launch`, whose overrides are set, the session's instructions, for
/// the session whose folder is `artifacts`, with how to use `served`, the
/// tools of rho's the launch serves, if any. Returns what to keep once the
/// turn shows the agent got them.
#[must_use = "the instructions are kept only once the turn completes"]
pub(super) fn instruct(
    launch: &mut ExternalLaunch,
    artifacts: &Path,
    served: Option<&ServedToolGuide>,
) -> Option<Unkept> {
    let home = crate::paths::home_dir();
    let SessionInstructions {
        text: instructions,
        resumed,
    } = launch.give_session_instructions(home.as_deref(), served);
    let is_kept = |file: &str| {
        std::fs::read_to_string(artifacts.join(file)).is_ok_and(|kept| kept == instructions)
    };
    let owed = artifacts.join(COMPACTED_FILE);
    let (sends, again) = match (resumed, launch.resumes()) {
        (ResumedInstructions::Refreshed, _) => (None, None),
        (ResumedInstructions::KeptFromStart, false) => {
            (Some(&[INSTRUCTIONS_FILE, STARTED_WITH_FILE][..]), None)
        }
        (ResumedInstructions::KeptFromStart, true) => {
            let again = (!is_kept(STARTED_WITH_FILE)).then(|| updated(&instructions));
            // A session that predates the file never got them.
            let sends = (!is_kept(INSTRUCTIONS_FILE)).then_some(&[INSTRUCTIONS_FILE][..]);
            // A message this turn's prompt owes the agent has them already.
            if sends.is_some() && !(owed.exists() && again.is_some()) {
                launch.overrides_mut().preamble = Some(updated(&instructions));
            }
            (sends, again)
        }
    };
    let overrides = launch.overrides_mut();
    overrides.after_compaction = after_compaction(again, overrides.reread_after_compaction)
        .map(|text| AfterCompaction::new(text, owed));
    sends.map(|files| Unkept {
        paths: files.iter().map(|file| artifacts.join(file)).collect(),
        instructions,
    })
}

/// Instructions a run sent that the session's folder does not keep yet.
pub(super) struct Unkept {
    paths: Vec<std::path::PathBuf>,
    instructions: String,
}

impl Unkept {
    /// Keeps them, once the turn completed: a turn that failed sends them
    /// again next time, which costs only tokens.
    pub(super) fn keep(self) {
        let Self {
            paths,
            instructions,
        } = self;
        for path in paths {
            if let Err(error) =
                crate::config_writer::write_bytes_atomically(&path, instructions.as_bytes())
            {
                tracing::warn!(
                    path = %path.display(),
                    %error,
                    "could not keep the instructions the agent's session got"
                );
            }
        }
    }
}

/// What the agent reads after it compacted its conversation: its
/// instructions `again`, if it may have lost them, and, if it `rereads`,
/// that it read the files they name again. `None` when it needs neither.
fn after_compaction(again: Option<String>, rereads: bool) -> Option<String> {
    if again.is_none() && !rereads {
        return None;
    }
    let told = [
        Some("This is from rho, not a new task: this conversation was compacted, so earlier messages are now a summary.".to_owned()),
        again,
        rereads.then(|| "If your instructions name files to keep and reread, such as a brief, read them again in full now, before going on.".to_owned()),
    ];
    Some(told.into_iter().flatten().collect::<Vec<_>>().join("\n\n"))
}

/// Tells the agent `instructions` replace the ones its session started
/// with, ahead of the turn's prompt, which clients show without it.
fn updated(instructions: &str) -> String {
    format!(
        "rho updated your instructions for this session. They replace the ones it started with:\n\n{}",
        crate::prompt::agent_session::in_prompt(instructions)
    )
}
