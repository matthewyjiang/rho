//! Prompt context that has not reached a model yet.
//!
//! A prompt whose command runs no model turn, such as `/compact` or a
//! `/workflow:` start, or that ends before its turn runs, leaves its
//! context with the session for its next model turn. T3 Code states its
//! instructions on a thread's first prompt alone, so a thread that opens
//! with a command still gets them. A new fork opens holding its word to
//! the model that it is one (see `fork.rs`). The session holds it in memory
//! only: a session the daemon unloads drops it.
//!
//! In a session another runtime's agent runs, a command of the agent's
//! leaves its context too (see `acp_turns`). That session keeps it in its
//! folder, so an unload or a restart loses none, also once it moved to Rho's
//! loop. A session that moves to an agent takes what it holds along there
//! ([`LoadedSession::keep_held_context_in`]).

use std::{
    path::{Path, PathBuf},
    sync::{Arc, PoisonError},
};

use super::LoadedSession;
use rho_sessions::app::prompt_content::PromptContext;

/// Where in the folder of a session another runtime's agent runs its context
/// is kept.
const HELD_CONTEXT_FILE: &str = "held-context.json";

/// The context a session holds for its next model turn.
#[derive(Default)]
pub(super) struct HeldContext {
    pub(super) context: PromptContext,
    /// The folder that keeps what an agent that ran the session left, and
    /// what the session holds from then on.
    folder: Option<PathBuf>,
}

impl From<PromptContext> for HeldContext {
    fn from(context: PromptContext) -> Self {
        Self {
            context,
            folder: None,
        }
    }
}

impl HeldContext {
    /// What a session on Rho's loop holds, whose folder `artifacts` an agent
    /// that ran it may have left context in.
    pub(super) fn in_folder(artifacts: &Path) -> Self {
        Self {
            context: PromptContext::default(),
            folder: kept_in(artifacts).exists().then(|| artifacts.to_path_buf()),
        }
    }
}

/// A prompt's context until a model turn sends it. Dropped unsent, it goes
/// back to its session for the next prompt.
pub(super) struct UnsentContext {
    session: Arc<LoadedSession>,
    /// The file that keeps it, for a session that has one.
    file: Option<PathBuf>,
    context: Option<PromptContext>,
}

impl UnsentContext {
    /// `context` after the context `session` held, which it takes.
    pub(super) fn take(session: &Arc<LoadedSession>, context: PromptContext) -> Self {
        let folder = session.lock_held_context().folder.clone();
        Self::with_file(session, folder.as_deref().map(kept_in), context)
    }

    /// [`Self::take`], for a session that keeps what it holds in its folder
    /// `artifacts`. The file stays until the run that sent the context ends:
    /// a daemon killed before then sends it again.
    pub(super) fn take_kept(
        session: &Arc<LoadedSession>,
        artifacts: &Path,
        context: PromptContext,
    ) -> Self {
        Self::with_file(session, Some(kept_in(artifacts)), context)
    }

    /// `context` after what `file` keeps, after what `session` held in memory.
    fn with_file(
        session: &Arc<LoadedSession>,
        file: Option<PathBuf>,
        context: PromptContext,
    ) -> Self {
        let context = match file.as_deref().map(read) {
            None => context,
            Some(Ok(kept)) => context.after(kept),
            Some(Err(error)) => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::held_context", ?file, %error, "could not read the context the session holds");
                context
            }
        };
        let held = std::mem::take(&mut session.lock_held_context().context);
        Self {
            session: Arc::clone(session),
            file,
            context: Some(context.after(held)),
        }
    }

    /// The context, for the input of a run that says only later whether it
    /// sent it ([`Self::send`]).
    pub(super) fn held(&self) -> PromptContext {
        self.context.clone().unwrap_or_default()
    }

    /// The context, for the model input of the turn that sends it.
    pub(super) fn send(mut self) -> PromptContext {
        if let Some(file) = &self.file {
            if let Err(error) = remove(file) {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::held_context", path = %file.display(), %error, "could not clear the context the session sent");
            }
        }
        self.context.take().unwrap_or_default()
    }
}

impl Drop for UnsentContext {
    fn drop(&mut self) {
        // In the private chat, context belongs to that prompt alone. A
        // cancelled queued follow-up must not restrict the next direct turn.
        if matches!(self.session.bot, Some(rho_bot::BotSession::Chat(_))) {
            return;
        }
        if let Some(context) = self.context.take() {
            if let Some(file) = self.file.as_ref().filter(|_| !context.is_empty()) {
                match write(file, &context) {
                    Ok(()) => return,
                    // Held in memory, then, as a Rho session does.
                    Err(error) => {
                        tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::held_context", path = %file.display(), %error, "could not keep the context the session holds");
                    }
                }
            }
            self.session.lock_held_context().context = context;
        }
    }
}

/// The file that keeps the context of the session whose agent's folder is
/// `artifacts`. One that [`move_out_of`] moved, as by a switch that failed or
/// was cut short, goes back into the folder first, or is used where it is.
pub(super) fn kept_in(artifacts: &Path) -> PathBuf {
    let (file, beside) = (artifacts.join(HELD_CONTEXT_FILE), beside(artifacts));
    if !beside.exists() {
        return file;
    }
    let back = rho_other_agents::subagent::ensure_private_directory(artifacts)
        .and_then(|()| std::fs::rename(&beside, &file));
    match back {
        Ok(()) => file,
        Err(error) => {
            tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::held_context", path = %beside.display(), %error, "could not move the context the session holds back to its folder");
            beside
        }
    }
}

/// Moves the file [`kept_in`] `artifacts` out of that folder, for a switch
/// that replaces the folder. A rename, so no step of the switch, nor a
/// daemon killed between two, loses it.
pub(super) fn move_out_of(artifacts: &Path) -> std::io::Result<()> {
    match std::fs::rename(kept_in(artifacts), beside(artifacts)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        moved => moved,
    }
}

/// Where the file is while a switch replaces the folder `artifacts`.
fn beside(artifacts: &Path) -> PathBuf {
    let mut name = artifacts.as_os_str().to_owned();
    name.push("-");
    name.push(HELD_CONTEXT_FILE);
    PathBuf::from(name)
}

/// The context `file` keeps; none when there is no file.
fn read(file: &Path) -> std::io::Result<PromptContext> {
    match std::fs::read(file) {
        Ok(kept) => Ok(serde_json::from_slice(&kept)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(PromptContext::default()),
        Err(error) => Err(error),
    }
}

fn write(file: &Path, context: &PromptContext) -> std::io::Result<()> {
    rho_atomic_file::write_bytes_atomically(file, &serde_json::to_vec(context)?)
}

fn remove(file: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(file) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

impl LoadedSession {
    /// Moves the context the session holds in memory to its folder
    /// `artifacts`, for the agent it is handed to. It holds it there too if
    /// it stays on Rho's loop after all, so one turn sends it either way.
    pub(super) fn keep_held_context_in(&self, artifacts: &Path) -> anyhow::Result<()> {
        let mut held = self.lock_held_context();
        if held.context.is_empty() {
            return Ok(());
        }
        rho_other_agents::subagent::ensure_private_directory(artifacts)?;
        let file = kept_in(artifacts);
        write(&file, &held.context.clone().after(read(&file)?))?;
        *held = HeldContext {
            context: PromptContext::default(),
            folder: Some(artifacts.to_path_buf()),
        };
        Ok(())
    }

    fn lock_held_context(&self) -> std::sync::MutexGuard<'_, HeldContext> {
        self.held_context
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
#[path = "held_context_tests.rs"]
mod tests;
