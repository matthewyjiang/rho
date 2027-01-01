//! Native Rho extensions. A session selects files; each command pins the
//! frozen modules it consulted until its result has been annotated.
mod check;
mod definition;
mod engine;
mod grant;
mod install;
mod inventory;
mod log;
mod management;
mod run;
mod settings;
mod source;

use crate::session_secrets::SecretFilter;
use anyhow::Result;
pub use check::{check, Sample};
pub use definition::Definition;
use engine::{Loaded, DEADLINE};
pub use grant::Status;
pub use install::{apply_install, prepare};
pub use inventory::{inventory, set_enabled, Entry};
pub use management::{apply, list, permission_list, set_setting};
use rho_tools::{
    AfterCommand, CommandFuture, CommandHooks, CommandInput, CommandPlan, CommandResult,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Once, Weak},
    time::Instant,
};

pub(crate) static AUTHORING_SKILL: LazyLock<String> = LazyLock::new(|| {
    let (_, reference) = include_str!("../../../../../../docs/integrations/extensions.md")
        .split_once("<!-- extension-authoring -->")
        .expect("extension authoring reference in docs");
    [
        include_str!("../builtin_skills/rho-extension-authoring/SKILL.md"),
        reference,
    ]
    .concat()
});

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
    reported_change: Mutex<Option<Pause>>,
}
#[derive(PartialEq, Eq)]
struct Pause {
    approved: Option<[u8; 32]>,
    current: [u8; 32],
}
type Cache = Mutex<Option<Version>>;
type Sources = HashMap<(PathBuf, PathBuf), Weak<Cache>>;
struct Version {
    digest: [u8; 32],
    script: Arc<Loaded>,
}

enum Issue {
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
            reported_change: Mutex::default(),
        })
    }

    fn load(&self, notices: &Mutex<Vec<String>>) -> Result<Option<Arc<Loaded>>> {
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Neither the script nor its grant is identified by a timestamp.
        let source = inventory::source(&self.entry.path)?;
        let digest = Sha256::digest(source.as_bytes()).into();
        let grant = fs::read(&self.entry.grant)?;
        let approved = grant::Grant::approved_digest(self.entry.scope, &grant);
        {
            let mut last = self.reported_change.lock().unwrap();
            if approved != Some(digest) {
                // A new approval and a second edit can both occur between calls.
                let pause = Pause {
                    approved,
                    current: digest,
                };
                if last.as_ref() != Some(&pause) {
                    let id = self.entry.name().escape_debug();
                    let reason = if approved.is_some() {
                        "it changed since you enabled it"
                    } else {
                        "its earlier approval did not cover the exact file"
                    };
                    let name = self.entry.name();
                    let action = if !name.starts_with('-')
                        && name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
                    {
                        format!("run `rho extensions enable {id}`")
                    } else {
                        "open `/extensions`".to_owned()
                    };
                    notices.lock().unwrap().push(format!(
                        "extension {id} is off because {reason}; {action} to review and approve it"
                    ));
                    *last = Some(pause);
                }
                return Ok(None);
            }
            *last = None;
        }
        if let Some(version) = current.as_ref().filter(|v| v.digest == digest) {
            return Ok(Some(version.script.clone()));
        }
        let (ast, definition) = inventory::parse(&self.entry.path, source)?;
        let script = Arc::new(Loaded::load(ast, definition)?);
        *current = Some(Version {
            digest,
            script: script.clone(),
        });
        Ok(Some(script))
    }

    fn warn(&self, notices: &Mutex<Vec<String>>, issue: Issue) {
        self.warned.call_once(|| {
            let id = self.entry.name().escape_debug();
            let message = match issue {
                Issue::Log(error) => format!(
                    "extension {id} could not write log: {}",
                    error.to_string().escape_debug()
                ),
                Issue::Skipped(error) => format!(
                    "extension {id} skipped: {}",
                    error.to_string().escape_debug()
                ),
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
    notices: Mutex<Vec<String>>,
    preview: Option<Arc<check::Preview>>,
    command: CommandInput,
    secrets: SecretFilter,
}
struct Pinned {
    source: Arc<Source>,
    script: Arc<engine::Configured>,
    changed: bool,
}
struct Completion {
    input: Arc<Invocation>,
    text: String,
    callbacks: Vec<Pinned>,
}

#[derive(Clone)]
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
                    preview: None,
                    notices: Mutex::default(),
                    secrets: self.secrets.clone(),
                }),
                callbacks: Vec::new(),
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
                    let Some(script) = file.load(&input.notices)? else {
                        return Ok(None);
                    };
                    let script = script.configure(Some(&file.entry.settings_path))?;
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
                    Ok(None) => {}
                    Err(error) => source.warn(&completion.input.notices, Issue::Skipped(error)),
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
                            pin.source.warn(&self.input.notices, Issue::Log(error));
                        }
                    }
                    Err(error) => pin.source.warn(&self.input.notices, Issue::Skipped(error)),
                }
            }
            notes
        })
    }
    fn notices(&self) -> Vec<String> {
        self.input.notices.lock().unwrap().clone()
    }
}

#[cfg(all(test, unix))]
#[path = "extensions_tests.rs"]
pub(crate) mod tests;
