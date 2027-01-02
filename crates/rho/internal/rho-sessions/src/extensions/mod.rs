//! Native Rho extensions. A session selects files; each command pins the
//! frozen modules it consulted until its result has been annotated.
mod built_in;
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
mod tools;

use crate::session_secrets::SecretFilter;
use anyhow::Result;
pub use built_in::{host_script, host_scripts};
pub use check::{check, check_tool, Sample, ToolSample};
pub use definition::Definition;
use engine::{Guard, Loaded, Stage, DEADLINE};
pub use grant::Status;
pub use install::{apply_install, prepare};
pub use inventory::{inventory, set_enabled, Entry};
pub use management::{apply, list, permission_list, set_setting, tool_list};
use rho_sdk::{CancellationToken, CommandRestriction};
use rho_tools::{
    AfterCommand, CommandFuture, CommandHooks, CommandInput, CommandPlan, CommandResult,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, Once, Weak},
};
pub(crate) use tools::{for_session as tools_for_session, ExtensionTools};

pub const GUARD_SCOPE: &str = "Reads each shell command Rho is about to run, not other tools. If it breaks or its file changes, those commands are blocked until you review it or turn it off.";
pub const GUARD_ACTION: &str = "can stop them or ask you";

/// How to use one's own version of the built-in extension `id`.
pub fn replace_hint(id: &str) -> String {
    let name = id.split_once('/').map_or(id, |(_, name)| name);
    format!("To use your own version, put it at ~/.rho/extensions/{name}.star.")
}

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

pub(crate) fn for_session(secrets: SecretFilter) -> Option<Arc<dyn CommandHooks>> {
    match rho_other_agents::paths::rho_dir() {
        Ok(home) => Some(Arc::new(Extensions {
            files: inventory::Active::new(&home),
            secrets,
        })),
        Err(error) => {
            tracing::warn!(%error, "could not load extensions");
            None
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("review this guard before enabling it")]
struct UnreviewedGuard;

struct Source {
    entry: Entry,
    roots: Arc<inventory::Roots>,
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
    fn shared(entry: Entry, roots: Arc<inventory::Roots>) -> Arc<Self> {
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
            roots,
            current,
            warned: Once::new(),
            reported_change: Mutex::default(),
        })
    }

    /// What messages call it, as the lists do: that takes reading them all.
    fn title(&self) -> String {
        let entries = self.roots.inspect().unwrap_or_default();
        let this = entries.into_iter().find(|entry| entry.id == self.entry.id);
        let title = this.map_or_else(|| self.entry.id.clone(), |entry| entry.title());
        title.escape_debug().to_string()
    }

    /// `None` if it is off or needs another review, which `notices` then says.
    fn load(&self, notices: &Mutex<Vec<String>>, guard_only: bool) -> Result<Option<Arc<Loaded>>> {
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Neither the script nor its grant is identified by a timestamp.
        if let Status::Invalid(reason) = &self.entry.status {
            anyhow::bail!("{reason}");
        }
        let source = inventory::source(&self.entry.path)?;
        let digest = Sha256::digest(source.as_bytes()).into();
        let Some(grant) = inventory::grant_bytes(&self.entry.grant)? else {
            return Ok(None);
        };
        let approved = grant::Grant::approved_digest(&grant);
        if let Some(expected) = self.entry.guard {
            anyhow::ensure!(
                approved == Some(expected) && digest == expected,
                "changed since approval"
            );
        }
        {
            let mut last = self.reported_change.lock().unwrap();
            if approved != Some(digest) {
                // A new approval and a second edit can both occur between calls.
                let pause = Pause {
                    approved,
                    current: digest,
                };
                if last.as_ref() != Some(&pause) {
                    let title = self.title();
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
                        format!("run `rho extensions enable {name}`")
                    } else {
                        "open `/extensions`".to_owned()
                    };
                    notices.lock().unwrap().push(format!(
                        "extension {title} is off because {reason}; {action} to review and approve it"
                    ));
                    *last = Some(pause);
                }
                return Ok(None);
            }
            *last = None;
        }
        if let Some(version) = current.as_ref().filter(|v| {
            v.digest == digest && v.script.definition.guard == self.entry.guard.is_some()
        }) {
            return Ok(Some(version.script.clone()));
        }
        let (ast, definition) = inventory::parse(&self.entry.path, source)?;
        if !definition.git_hosts.is_empty() {
            return Ok(None);
        }
        anyhow::ensure!(
            definition.guard == self.entry.guard.is_some(),
            UnreviewedGuard
        );
        if guard_only && !definition.guard {
            return Ok(None);
        }
        let script = Arc::new(Loaded::load(ast, definition)?);
        *current = Some(Version {
            digest,
            script: script.clone(),
        });
        Ok(Some(script))
    }

    fn warn(&self, notices: &Mutex<Vec<String>>, issue: Issue) {
        self.warned.call_once(|| {
            let title = self.title();
            let message = match issue {
                Issue::Log(error) => format!(
                    "extension {title} could not write log: {}",
                    error.to_string().escape_debug()
                ),
                Issue::Skipped(error) => format!(
                    "extension {title} skipped: {}",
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

/// Runs `work` on a thread that may wait, until [`DEADLINE`] or until `parent`
/// is cancelled. Either cancels the token `work` gets.
async fn bounded<T: Send + 'static>(
    parent: &CancellationToken,
    work: impl FnOnce(CancellationToken) -> Result<T> + Send + 'static,
) -> Result<T> {
    let guard = rho_script::CancelOnDrop(CancellationToken::new());
    let cancelled = guard.0.clone();
    let job = tokio::task::spawn_blocking(move || work(cancelled));
    tokio::select! {
        biased;
        () = parent.cancelled() => anyhow::bail!("extension cancelled"),
        done = tokio::time::timeout(DEADLINE, job) => match done {
            Ok(result) => result?,
            Err(_) => anyhow::bail!("extension exceeded its {DEADLINE:?} deadline"),
        },
    }
}

impl Completion {
    fn plan(self, restriction: Option<CommandRestriction>) -> CommandPlan {
        let mut plan = CommandPlan::new(self.text.clone(), Box::new(self));
        plan.restriction = restriction;
        plan
    }

    async fn guards(&self) -> Option<CommandRestriction> {
        let mut asks = Vec::new();
        let mut key = Sha256::new();
        for pin in &self.callbacks {
            let Some(digest) = pin.source.entry.guard else {
                continue;
            };
            let (source, script) = (pin.source.clone(), pin.script.clone());
            let input = self.input.clone();
            let text = self.text.clone();
            let changed = pin.changed;
            let decided = bounded(&self.input.command.cancellation, move |cancelled| {
                let reply = script.invoke(input, &text, changed, Stage::Guard, &cancelled)?;
                Ok(reply.guard.map(|guard| (guard, source.title())))
            })
            .await;
            let plain = |reason: &str| {
                rho_other_agents::control_chars::escape_controls(
                    &self.input.secrets.filter_str(reason),
                    rho_other_agents::control_chars::LineBreaks::Escape,
                )
            };
            match decided {
                Err(error) => return Some(pin.source.failed(&self.input, error)),
                Ok(None) => continue,
                Ok(Some((Guard::Stop(reason), title))) => {
                    return Some(CommandRestriction::Stop(format!(
                        "Command stopped by guard {title}: {}",
                        plain(&reason)
                    )))
                }
                Ok(Some((Guard::Ask(reason), title))) => {
                    asks.push(format!("{title}: {}", plain(&reason)));
                }
            }
            key.update(pin.source.entry.id.as_bytes());
            key.update(digest);
            key.update(
                serde_json::to_vec(&pin.script.settings).expect("serializable extension settings"),
            );
        }
        (!asks.is_empty()).then(|| CommandRestriction::Ask {
            reason: asks.join("\n"),
            key: hex::encode(key.finalize()),
        })
    }
}

impl Source {
    fn failed(&self, input: &Invocation, error: anyhow::Error) -> CommandRestriction {
        let title = self.title();
        let detail = error.to_string();
        let detail = input.secrets.filter_str(&detail);
        CommandRestriction::Stop(format!(
            "Command not run: guard {title} failed ({}). Open /extensions to review or turn it off, then retry.",
            detail.escape_debug()
        ))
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
            let cancellation = completion.input.command.cancellation.clone();
            let files = match bounded(&cancellation, move |_| inventory.current()).await {
                Ok(files) => files,
                Err(error) => {
                    return completion.plan(Some(CommandRestriction::Stop(format!(
                        "Could not check command guards: {error:#}. Restore read access to the grants and retry."
                    ))));
                }
            };
            for source in files {
                if source.entry.status == Status::MissingGuard {
                    let title = source.title();
                    return completion.plan(Some(CommandRestriction::Stop(format!(
                        "Command not run: guard {title} is missing. Turn it off in /extensions, then retry."
                    ))));
                }
                let file = source.clone();
                let input = completion.input.clone();
                let command = completion.text.clone();
                let result = bounded(&cancellation, move |cancelled| {
                    let Some(script) = file.load(&input.notices, input.command.guard_only)? else {
                        return Ok(None);
                    };
                    let script = script.configure(Some(&file.entry.settings_path))?;
                    let change = if input.command.guard_only {
                        None
                    } else {
                        script
                            .invoke(
                                input,
                                &command,
                                /*changed*/ false,
                                Stage::Before,
                                &cancelled,
                            )?
                            .text
                    };
                    Ok(Some((script, change)))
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
                    Err(error) if source.entry.guard.is_some() || error.is::<UnreviewedGuard>() => {
                        let stop = source.failed(&completion.input, error);
                        return completion.plan(Some(stop));
                    }
                    Err(error) => source.warn(&completion.input.notices, Issue::Skipped(error)),
                }
            }
            let restriction = completion.guards().await;
            completion.plan(restriction)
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
                match bounded(&self.input.command.cancellation, move |cancelled| {
                    script.invoke(input, &text, changed, Stage::After(result), &cancelled)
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
