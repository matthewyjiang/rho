//! The instructions rho gives the agent that runs a daemon session on
//! another runtime, each turn: its session definition's text, how to write
//! for rho's clients, how to use the tools of rho's the turn serves it, and
//! the AGENTS.md files and skills it does not find itself
//! ([`rho_sessions::prompt::agent_session`]).
//!
//! A runtime that takes a resumed session's system prompt anew (agy) gets
//! them as each run's system prompt. One that keeps the system prompt the
//! session started with (Claude Code) gets them as its first run's, and the
//! session's folder keeps what it got ([`INSTRUCTIONS_FILE`]): a later turn
//! whose instructions differ, because an AGENTS.md file or rho changed,
//! sends them ahead of its prompt, which clients show as the person wrote
//! it. One that takes no system prompt (Devin) gets them ahead of its first
//! run's prompt instead, and later turns as Claude Code's do. A command of
//! the agent's carries none, so what it left out goes with the next message.
//!
//! An agent that compacts its own conversation keeps a summary of it, which
//! may drop what a prompt told it. So once a turn sent instructions that
//! way ([`IN_PROMPT_FILE`]), the run sends them again after a compaction.
//! Where the run's caller asks, it also has the agent read the files they
//! name again. What a turn ended before sending, the next turn's prompt
//! carries ([`AfterCompaction`]). Devin's first prompt does not count,
//! though its instructions are in it: Devin is not known to report
//! compactions.

use std::path::Path;

use rho_other_agents::cli_runtime::{after_compaction::AfterCompaction, PromptKind};
use rho_sessions::{
    app::agent_binding::{ExternalLaunch, ResumedInstructions, SessionInstructions},
    prompt::{agent_session::ServedToolGuide, UnreadInstructions},
};

/// The instructions the agent's session last got, kept in the session's
/// folder for a runtime that keeps the first ones.
const INSTRUCTIONS_FILE: &str = "instructions.md";

/// Marks that a turn's prompt carried instructions, which the conversation
/// alone then holds. A session whose prompts did before rho kept the mark
/// lacks it until they next change.
const IN_PROMPT_FILE: &str = "instructions-in-prompt";

/// Marks that the agent compacted its conversation and has yet to hear what
/// the run tells it then.
const COMPACTED_FILE: &str = "compacted";

/// Gives `launch`, whose overrides are set, the session's instructions, for
/// the session whose folder is `artifacts`, with how to use `served`, the
/// tools of rho's the launch serves, if any.
pub(super) fn instruct(
    launch: &mut ExternalLaunch,
    artifacts: &Path,
    served: Option<&ServedToolGuide>,
) -> Instructed {
    let home = rho_other_agents::paths::home_dir();
    let SessionInstructions {
        text: instructions,
        resumed,
        unread,
    } = launch.give_session_instructions(home.as_deref(), served);
    for file in &unread {
        tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::acp_instructions", "{file}");
    }
    let path = artifacts.join(INSTRUCTIONS_FILE);
    let in_prompt = artifacts.join(IN_PROMPT_FILE);
    // A command leaves changed instructions for the next ordinary message.
    let carries = launch.overrides_mut().prompt_kind == PromptKind::Message;
    let (sends, again) = match (resumed, launch.resumes()) {
        (ResumedInstructions::Refreshed, _) => (false, false),
        (ResumedInstructions::KeptFromStart, false) => (true, false),
        (ResumedInstructions::KeptFromStart, true) => {
            // A session that predates the file never got them.
            let sends =
                carries && !std::fs::read_to_string(&path).is_ok_and(|kept| kept == instructions);
            if sends {
                launch.overrides_mut().preamble = Some(updated(&instructions));
                write(&in_prompt, "");
            }
            (sends, sends || in_prompt.exists())
        }
    };
    let overrides = launch.overrides_mut();
    overrides.after_compaction = after_compaction(
        again.then(|| updated(&instructions)),
        overrides.reread_after_compaction,
    )
    .map(|text| AfterCompaction::new(text, artifacts.join(COMPACTED_FILE)));
    Instructed {
        unkept: sends.then_some(Unkept { path, instructions }),
        unread,
    }
}

/// Writes `text` to `path`, in the session's folder.
fn write(path: &Path, text: &str) {
    if let Err(error) = rho_atomic_file::write_bytes_atomically(path, text.as_bytes()) {
        tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::acp_instructions",
            path = %path.display(),
            %error,
            "could not note the instructions the agent's session got"
        );
    }
}

/// What [`instruct`] leaves its caller to do.
#[must_use]
pub(super) struct Instructed {
    /// What to keep once the turn shows the agent got its instructions.
    pub(super) unkept: Option<Unkept>,
    /// The AGENTS.md files the instructions lack because they could not be
    /// read, for the person.
    pub(super) unread: Vec<UnreadInstructions>,
}

/// Instructions a run sent that the session's folder does not keep yet.
pub(super) struct Unkept {
    path: std::path::PathBuf,
    instructions: String,
}

impl Unkept {
    /// Keeps them, once the turn completed: a turn that failed sends them
    /// again next time, which costs only tokens.
    pub(super) fn keep(self) {
        let Self { path, instructions } = self;
        write(&path, &instructions);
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
        rho_sessions::prompt::agent_session::in_prompt(instructions)
    )
}
