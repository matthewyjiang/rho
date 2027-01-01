//! Native Rho extensions. A session selects files; each command pins the
//! frozen modules it consulted until its result has been annotated.
mod definition;
mod engine;
mod inventory;
mod log;
mod run;

use crate::session_secrets::SecretFilter;
use anyhow::{ensure, Result};
pub use definition::Definition;
use engine::{Loaded, DEADLINE};
pub use inventory::{inventory, set_enabled, Entry, Status};
use rho_tools::{
    AfterCommand, CommandFuture, CommandHooks, CommandInput, CommandPlan, CommandResult,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Once, Weak},
    time::{Instant, SystemTime},
};

pub(crate) fn for_session(cwd: &Path, secrets: SecretFilter) -> Option<Arc<dyn CommandHooks>> {
    let home = rho_other_agents::paths::rho_dir().ok()?;
    match inventory::active(&home, cwd) {
        Ok(files) => Some(Arc::new(Extensions { files, secrets })),
        Err(error) => {
            tracing::warn!(%error, "could not load extensions");
            None
        }
    }
}

struct Source {
    entry: Entry,
    current: Arc<Cache>,
    warned: Once,
}
type Cache = Mutex<Option<Version>>;
type Sources = HashMap<(PathBuf, PathBuf), Weak<Cache>>;
type Stamp = (SystemTime, u64);
struct Version {
    stamp: [Stamp; 2],
    digest: [u8; 32],
    script: Option<Arc<Loaded>>,
}
fn stamp(path: &Path) -> Result<Stamp> {
    let info = fs::symlink_metadata(path)?;
    ensure!(info.is_file(), "expected a regular extension file");
    Ok((info.modified()?, info.len()))
}

enum Issue {
    Changed,
    Skipped(anyhow::Error),
    Log(anyhow::Error),
}

impl Source {
    fn shared(entry: Entry) -> Arc<Self> {
        static FILES: LazyLock<Mutex<Sources>> = LazyLock::new(Default::default);
        let mut files = FILES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        files.retain(|_, file| file.strong_count() != 0);
        let slot = files
            .entry((entry.path.clone(), entry.grant.clone()))
            .or_default();
        let current = slot.upgrade().unwrap_or_else(|| {
            let current = Arc::default();
            *slot = Arc::downgrade(&current);
            current
        });
        Arc::new(Self {
            entry,
            current,
            warned: Once::new(),
        })
    }

    fn load(&self) -> Result<Option<Arc<Loaded>>> {
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stamp = [stamp(&self.entry.path)?, stamp(&self.entry.grant)?];
        // A checkout may preserve timestamps and lengths. Only the user's
        // own files may take the metadata shortcut.
        if matches!(self.entry.scope, inventory::Scope::Project)
            || current.as_ref().is_none_or(|v| v.stamp != stamp)
        {
            let source = self.entry.source()?;
            let digest = Sha256::digest(source.as_bytes()).into();
            if let Some(previous) = current
                .as_mut()
                .filter(|v| v.stamp[1] == stamp[1] && v.digest == digest)
            {
                previous.stamp = stamp;
            } else {
                let script = self.entry.approved_module(source, &digest)?.map(Arc::new);
                *current = Some(Version {
                    stamp,
                    digest,
                    script,
                });
            }
        }
        Ok(current.as_ref().and_then(|version| version.script.clone()))
    }

    fn warn(&self, notices: &Mutex<Vec<String>>, issue: Issue) {
        self.warned.call_once(|| {
            let id = self.entry.id.escape_debug();
            let message = match issue {
                Issue::Log(error) => format!("extension {id} could not write log: {}", error.to_string().escape_debug()),
                Issue::Skipped(error) => format!("extension {id} skipped: {}", error.to_string().escape_debug()),
                Issue::Changed => format!("extension {id} is off because it changed since you enabled it; run `rho extensions enable {id}` to review it"),
            };
            notices.lock().unwrap().push(message);
        });
    }
}

struct Extensions {
    files: Arc<inventory::Active>,
    secrets: SecretFilter,
}
struct Invocation {
    command: CommandInput,
    secrets: SecretFilter,
}
struct Pinned {
    source: Arc<Source>,
    script: Arc<Loaded>,
    changed: bool,
}
struct Completion {
    input: Arc<Invocation>,
    text: String,
    callbacks: Vec<Pinned>,
    notices: Mutex<Vec<String>>,
}

struct Deadline {
    until: Instant,
    cancelled: rho_sdk::CancellationToken,
}

// Dropping the awaiting future does not stop spawn_blocking.
struct CancelOnDrop(rho_sdk::CancellationToken);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

async fn bounded<T: Send + 'static>(
    work: impl FnOnce(Deadline) -> Result<T> + Send + 'static,
) -> Result<T> {
    let guard = CancelOnDrop(rho_sdk::CancellationToken::new());
    let deadline = Deadline {
        until: Instant::now() + DEADLINE,
        cancelled: guard.0.clone(),
    };
    let job = tokio::task::spawn_blocking(move || work(deadline));
    match tokio::time::timeout(DEADLINE, job).await {
        Ok(result) => result?,
        Err(_) => anyhow::bail!("extension exceeded its {DEADLINE:?} deadline"),
    }
}

impl CommandHooks for Extensions {
    fn before(&self, input: CommandInput) -> CommandFuture<'_, CommandPlan> {
        Box::pin(async move {
            let mut completion = Completion {
                text: input.text.clone(),
                input: Arc::new(Invocation {
                    command: input,
                    secrets: self.secrets.clone(),
                }),
                callbacks: Vec::new(),
                notices: Mutex::default(),
            };
            let inventory = self.files.clone();
            let files = match bounded(move |_| inventory.current()).await {
                Ok(files) => files,
                Err(error) => {
                    tracing::warn!(%error, "could not load extensions");
                    return CommandPlan::new(completion.text.clone(), Box::new(completion));
                }
            };
            for source in files {
                let file = source.clone();
                let input = completion.input.clone();
                let command = completion.text.clone();
                let result = bounded(move |deadline| {
                    let Some(script) = file.load()? else {
                        return Ok(None);
                    };
                    let change = script.invoke(
                        input, &command, /*changed*/ false, /*result*/ None, deadline,
                    )?;
                    Ok(Some((script, change.text)))
                })
                .await;
                match result {
                    Ok(Some((script, change))) => {
                        let changed = change.as_ref().is_some_and(|new| new != &completion.text);
                        if let Some(new) = change {
                            completion.text = new;
                        }
                        completion.callbacks.push(Pinned {
                            source,
                            script,
                            changed,
                        });
                    }
                    Ok(None) => source.warn(&completion.notices, Issue::Changed),
                    Err(error) => source.warn(&completion.notices, Issue::Skipped(error)),
                }
            }
            CommandPlan::new(completion.text.clone(), Box::new(completion))
        })
    }
}

impl AfterCommand for Completion {
    fn after(&self, result: CommandResult) -> CommandFuture<'_, Vec<String>> {
        Box::pin(async move {
            let mut notes = Vec::new();
            for pin in self.callbacks.iter().rev() {
                let script = pin.script.clone();
                let changed = pin.changed;
                let text = self.text.clone();
                let input = self.input.clone();
                match bounded(move |deadline| {
                    script.invoke(input, &text, changed, Some(result), deadline)
                })
                .await
                {
                    Ok(reply) => {
                        notes.extend(reply.text);
                        if let Some(error) = reply.log_error {
                            pin.source.warn(&self.notices, Issue::Log(error));
                        }
                    }
                    Err(error) => pin.source.warn(&self.notices, Issue::Skipped(error)),
                }
            }
            notes
        })
    }
    fn notices(&self) -> Vec<String> {
        self.notices.lock().unwrap().clone()
    }
}

#[cfg(all(test, unix))]
#[path = "extensions_tests.rs"]
pub(crate) mod tests;
