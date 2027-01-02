//! Hooks a person saved in a hooks file (`rho/hooks/config/set` and
//! `rho/hooks/file/set`), for the sessions open then.
//!
//! An open session takes what was saved and nothing else of the file: its
//! other hooks stay as it runs them, even where the file changed since,
//! because an agent can edit it. Only the person's `/hooks` reads the files
//! again.
//!
//! What a save makes of a session's hooks is decided as it is saved and kept
//! by its engine ([`HookEngine::save_for_later`]), until its turn has ended.

use std::{collections::BTreeSet, path::Path, sync::Arc};

use super::{
    catalog::HookCatalog,
    config::{parse_hooks_file, HookConfigError, ParsedHooks},
    dispatch::HookEngine,
    running_inside_hook, HookPipeline, HookPorts, HookSource,
};
use crate::{
    session_environment::SessionEnvironment, tools::canonical_tool_names,
    workspace::known_project_root,
};

/// What of a hooks file was saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavedPart {
    /// These hooks, put or removed, by their IDs.
    Hooks(BTreeSet<String>),
    /// The whole file.
    Whole,
}

/// A hooks file's text as it was saved, and what of it was.
#[derive(Clone, Debug)]
pub struct SavedHooks {
    pub(super) path: std::path::PathBuf,
    pub(super) source: HookSource,
    pub(super) part: SavedPart,
    pub(super) file: ParsedHooks,
}

impl SavedHooks {
    /// `part` of `text`, now the user's hooks file at `path`; `None` once
    /// the file is deleted.
    pub fn user(path: &Path, text: Option<&str>, part: SavedPart) -> Result<Self, HookConfigError> {
        Self::read(path, text, part, HookSource::User, /*root*/ None)
    }

    /// As [`Self::user`], of the project at `root`.
    pub fn project(
        root: &Path,
        text: Option<&str>,
        part: SavedPart,
    ) -> Result<Self, HookConfigError> {
        let path = super::project_hooks_path(root);
        Self::read(&path, text, part, HookSource::Project, Some(root))
    }

    fn read(
        path: &Path,
        text: Option<&str>,
        part: SavedPart,
        source: HookSource,
        root: Option<&Path>,
    ) -> Result<Self, HookConfigError> {
        let file = text.map_or_else(
            || Ok(ParsedHooks::default()),
            |text| parse_hooks_file(path, text, source, root, canonical_tool_names()),
        )?;
        Ok(Self {
            path: path.to_path_buf(),
            source,
            part,
            file,
        })
    }

    /// Whether hook `id` is as it was saved, not as a session runs it. One
    /// that is wrong in the file is never: the session keeps it.
    pub(super) fn holds(&self, id: &str) -> bool {
        let wrong = |error: &HookConfigError| error.hook_id.as_deref() == Some(id);
        match &self.part {
            SavedPart::Hooks(ids) => ids.contains(id),
            SavedPart::Whole => !self.file.wrong.iter().any(wrong),
        }
    }
}

/// What a save comes to for one open session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedFor {
    /// The session doesn't load the file.
    Others,
    /// It takes the hooks once its turn has ended.
    TurnEnd,
    /// It started without this kind of hook, so it keeps those it runs until
    /// it is opened again.
    Reopen,
}

/// Which hooks a session runs of its files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HookTakes {
    All,
    /// Those that may block a tool alone ([`HookCatalog::retain_blocking`]).
    Blocking,
}

/// An open session's hooks, reached without its turn slot, which a turn
/// holds.
#[derive(Clone)]
pub struct OpenHooks {
    /// `None` for a session that started without hooks.
    engine: Option<Arc<HookEngine>>,
    ports: HookPorts,
    takes: HookTakes,
    environment: SessionEnvironment,
    project: Option<std::path::PathBuf>,
}

impl OpenHooks {
    /// Those of a session in `cwd` and `environment` that runs `hooks`.
    pub(crate) fn new(
        hooks: Option<&HookPipeline>,
        takes: HookTakes,
        cwd: &Path,
        environment: &SessionEnvironment,
    ) -> Self {
        Self {
            engine: hooks.map(|hooks| Arc::clone(hooks.engine())),
            ports: HookPorts::of(hooks),
            takes,
            environment: environment.clone(),
            project: known_project_root(cwd).map(|root| super::project_hooks_path(&root)),
        }
    }

    /// Has the session run `saved` from its turn's end on ([`Self::settle`]),
    /// if it can.
    pub fn save(&self, saved: &SavedHooks) -> SavedFor {
        let loads = match saved.source {
            HookSource::User => true,
            HookSource::Project => {
                self.environment.project_trust().hooks.is_trusted()
                    && self.project.as_deref() == Some(saved.path.as_path())
            }
        };
        if !loads || running_inside_hook(&self.environment.current()) {
            return SavedFor::Others;
        }
        let Some(engine) = &self.engine else {
            let mut run = HookCatalog::default().with_saved(saved);
            if self.takes == HookTakes::Blocking {
                run.retain_blocking();
            }
            return match self.ports.missing(&run) {
                Some(_) => SavedFor::Reopen,
                None => SavedFor::Others,
            };
        };
        let fits = engine.save_for_later(|runs| {
            let next = runs.with_saved(saved);
            self.ports.missing(&next).is_none().then_some(next)
        });
        match fits {
            true => SavedFor::TurnEnd,
            false => SavedFor::Reopen,
        }
    }

    /// Runs what was saved since the last call. Call between turns.
    pub fn settle(&self) {
        let saved = self.engine.as_ref().and_then(|engine| engine.run_saved());
        if let Some(catalog) = saved {
            self.environment.watch().replace(catalog.problems());
        }
    }
}

#[cfg(test)]
#[path = "saved_tests.rs"]
mod tests;
