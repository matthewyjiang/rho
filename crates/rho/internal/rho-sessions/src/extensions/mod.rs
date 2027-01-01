//! Native Rho extensions. Sessions select files, not interpreters. A shell
//! plan retains the exact code it consulted until that command returns.
mod definition;
mod engine;
mod inventory;
mod log;
mod run;

use crate::workspace::ProjectTrusts;
use anyhow::{ensure, Result};
pub use definition::Definition;
use engine::{Loaded, DEADLINE};
pub use inventory::{inventory, set_enabled, Entry};
use rho_tools::{
    AfterCommand, CommandFuture, CommandHooks, CommandInput, CommandPlan, CommandResult,
};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Once, Weak},
    time::SystemTime,
};

pub(crate) fn for_session(cwd: &Path, trust: ProjectTrusts) -> Option<Arc<dyn CommandHooks>> {
    let home = rho_other_agents::paths::rho_dir().ok()?;
    match inventory::active(&home, cwd, trust.extensions) {
        Ok(files) if !files.is_empty() => Some(Arc::new(Extensions(files))),
        Ok(_) => None,
        Err(error) => {
            tracing::warn!(%error,"could not load extensions");
            None
        }
    }
}

struct Source {
    path: PathBuf,
    grant: PathBuf,
    current: Mutex<Option<Version>>,
}
struct Version {
    stamp: [(SystemTime, u64); 2],
    script: Option<Arc<Loaded>>,
    warning: Arc<Once>,
}

fn stamp(path: &Path) -> Result<(SystemTime, u64)> {
    let info = fs::symlink_metadata(path)?;
    ensure!(info.is_file(), "expected a regular extension file");
    Ok((info.modified()?, info.len()))
}

impl Source {
    fn shared(path: PathBuf, grant: PathBuf) -> Arc<Self> {
        static FILES: LazyLock<Mutex<HashMap<PathBuf, Weak<Source>>>> =
            LazyLock::new(Default::default);
        let mut files = FILES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        files.retain(|_, file| file.strong_count() != 0);
        let slot = files.entry(grant.clone()).or_default();
        if let Some(file) = slot.upgrade() {
            return file;
        }
        let file = Arc::new(Self {
            path,
            grant,
            current: Mutex::default(),
        });
        *slot = Arc::downgrade(&file);
        file
    }

    fn load(&self) -> Option<Pinned> {
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stamp = [stamp(&self.path).ok()?, stamp(&self.grant).ok()?];
        if current.as_ref().is_none_or(|v| v.stamp != stamp) {
            let warning = Arc::new(Once::new());
            let script = match self.compile() {
                Ok(script) => Some(Arc::new(script)),
                Err(error) => {
                    warn(&warning, &self.path, &error);
                    None
                }
            };
            *current = Some(Version {
                stamp,
                script,
                warning,
            });
        }
        let version = current.as_ref()?;
        Some(Pinned {
            script: version.script.clone()?,
            warning: version.warning.clone(),
            path: self.path.clone(),
            changed: false,
        })
    }

    fn compile(&self) -> Result<Loaded> {
        let ast = inventory::parse(&self.path)?;
        let definition = Definition::read(&ast)?;
        ensure!(
            inventory::granted(&self.grant, &definition),
            "declaration changed; review and enable again"
        );
        Loaded::load(ast, definition)
    }
}

fn warn(once: &Once, path: &Path, error: &anyhow::Error) {
    once.call_once(|| tracing::warn!(?path,%error,"extension skipped"));
}

struct Extensions(Vec<Arc<Source>>);
#[derive(Clone)]
struct Pinned {
    script: Arc<Loaded>,
    warning: Arc<Once>,
    path: PathBuf,
    changed: bool,
}
struct Completion {
    input: Arc<CommandInput>,
    text: String,
    callbacks: Vec<Pinned>,
}

impl CommandHooks for Extensions {
    fn before(&self, input: CommandInput) -> CommandFuture<'_, CommandPlan> {
        Box::pin(async move {
            let input = Arc::new(input);
            let mut text = input.text.clone();
            let mut callbacks = Vec::new();
            for source in &self.0 {
                let source = source.clone();
                let input = input.clone();
                let command = text.clone();
                let job = tokio::task::spawn_blocking(move || {
                    let mut pin = source.load()?;
                    match pin.script.invoke(input, &command, /*changed*/ false, None) {
                        Ok(change) => {
                            pin.changed = change.as_ref().is_some_and(|new| new != &command);
                            Some((pin, change))
                        }
                        Err(error) => {
                            warn(&pin.warning, &pin.path, &error);
                            None
                        }
                    }
                });
                if let Ok(Ok(Some((pin, change)))) = tokio::time::timeout(DEADLINE, job).await {
                    if let Some(new) = change {
                        text = new;
                    }
                    callbacks.push(pin);
                }
            }
            CommandPlan::new(
                text.clone(),
                Box::new(Completion {
                    input,
                    text,
                    callbacks,
                }),
            )
        })
    }
}

impl AfterCommand for Completion {
    fn after(&self, result: CommandResult) -> CommandFuture<'_, Vec<String>> {
        Box::pin(async move {
            let mut notes = Vec::new();
            for pin in self.callbacks.iter().rev() {
                let callback = pin.clone();
                let text = self.text.clone();
                let input = self.input.clone();
                let job = tokio::task::spawn_blocking(move || {
                    callback
                        .script
                        .invoke(input, &text, callback.changed, Some(result))
                });
                match tokio::time::timeout(DEADLINE, job).await {
                    Ok(Ok(Ok(Some(note)))) => notes.push(note),
                    Ok(Ok(Ok(None))) => {}
                    Ok(Ok(Err(error))) => warn(&pin.warning, &pin.path, &error),
                    _ => warn(
                        &pin.warning,
                        &pin.path,
                        &anyhow::anyhow!("after_command did not finish"),
                    ),
                }
            }
            notes
        })
    }
}
