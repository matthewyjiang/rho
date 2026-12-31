//! `rho/skills/*`: the skills a session would find, as discovery finds them
//! ([`rho_sessions::skills::Found`]), and the user's own added, edited and deleted
//! (`store.rs`).
//!
//! The user's are found through the home, not `RHO_HOME`, as a session finds
//! them. A session reads a skill each time it loads one, so a write tells
//! no session.
//!
//! A write holds one lock for both user folders from the read its revision
//! is checked against through its last change, so no other daemon changes
//! them in between. A text editor or an agent's tools take no lock.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use rho_protocol::{
    self as wire, RpcError, SkillInfo, SkillOverride, SkillsDeleteParams, SkillsDeleteResponse,
    SkillsFileGetParams, SkillsFileGetResponse, SkillsFileSetParams, SkillsFileSetResponse,
    SkillsListParams, SkillsListResponse,
};

use super::{
    configured::{self, Place},
    text_file::{fitting, invalid, shown, unreadable},
};
use rho_atomic_file::link_destination;
use rho_other_agents::paths::without_verbatim_prefix;
use rho_sessions::blocking::host_work as blocking;
use rho_sessions::{
    plugins::PluginScope,
    skills::{Candidate, Found, Origin, Standing, Unusable, UserFolder, SKILL_FILE},
};

mod folder;
mod store;

/// The daemon user's own skills.
pub(super) struct Skills {
    /// The home they are under, when there is one.
    home: Option<PathBuf>,
    /// Held through an edit, so this daemon's edits wait for each other
    /// instead of finding the lock held.
    edits: Mutex<()>,
}

impl Skills {
    pub(super) fn new() -> Self {
        Self {
            home: rho_other_agents::paths::home_dir(),
            edits: Mutex::new(()),
        }
    }

    pub(super) async fn list(params: SkillsListParams) -> Result<SkillsListResponse, RpcError> {
        let place = Place::parse(params.workspace.as_deref(), &params.environment)?;
        blocking(move || {
            fitting(SkillsListResponse::new(list(&find(&place)?)), || {
                "the skills".to_owned()
            })
        })
        .await?
    }

    pub(super) async fn read(
        params: SkillsFileGetParams,
    ) -> Result<SkillsFileGetResponse, RpcError> {
        let place = Place::parse(params.workspace.as_deref(), &params.environment)?;
        blocking(move || {
            let read = get(&find(&place)?, &params.source, &params.name)?;
            let files = read.files.len();
            fitting(read, || {
                format!(
                    "skill '{}' and the names of its {files} other files",
                    params.name
                )
            })
        })
        .await?
    }

    pub(super) async fn write(
        self: &Arc<Self>,
        params: SkillsFileSetParams,
    ) -> Result<SkillsFileSetResponse, RpcError> {
        self.edit(move |home| store::set(home, params)).await
    }

    pub(super) async fn delete(
        self: &Arc<Self>,
        params: SkillsDeleteParams,
    ) -> Result<SkillsDeleteResponse, RpcError> {
        self.edit(move |home| store::delete(home, params)).await
    }

    /// Runs `edit`, given the home, off the async workers once this daemon's
    /// other skill edits are done.
    async fn edit<T: Send + 'static>(
        self: &Arc<Self>,
        edit: impl FnOnce(&Path) -> Result<T, RpcError> + Send + 'static,
    ) -> Result<T, RpcError> {
        let skills = Arc::clone(self);
        blocking(move || {
            let _editing = skills.edits.lock().unwrap_or_else(PoisonError::into_inner);
            edit(skills.home.as_deref().ok_or_else(configured::no_home)?)
        })
        .await?
    }
}

/// The skills a session at `place` finds.
fn find(place: &Place) -> Result<Found, RpcError> {
    let found = Found::find(&place.cwd, place.home.as_deref(), place.trusts);
    match &found.unread {
        Some((folder, error)) => Err(unreadable(folder, error)),
        None => Ok(found),
    }
}

fn list(found: &Found) -> Vec<SkillInfo> {
    found
        .iter()
        .map(|(candidate, standing)| listed(candidate, standing))
        .collect()
}

fn listed(candidate: &Candidate, standing: Standing<'_>) -> SkillInfo {
    let (skill, status) = match standing {
        Standing::Used(skill) => (Some(skill), wire::SkillStatus::Used),
        Standing::Overridden { skill, by } => (
            Some(skill),
            wire::SkillStatus::Overridden {
                by: SkillOverride::new(source(&by.origin), path(by)),
            },
        ),
        Standing::Skipped(message) => (
            None,
            wire::SkillStatus::Skipped {
                message: message.to_owned(),
            },
        ),
    };
    // Only the user's own can be changed. One that cannot be read is still
    // listed; reading it says why.
    let own = match (&candidate.origin, &candidate.dir) {
        (Origin::User(_), Some(dir)) if !dir.is_symlink() => {
            folder::Snapshot::of_own(dir).ok().map(|read| (dir, read))
        }
        _ => None,
    };
    let editable = own
        .as_ref()
        .is_some_and(|(dir, read)| read.text().is_some() && store::is_real(dir, &candidate.name));
    SkillInfo::new(
        candidate.name.clone(),
        skill.map(|skill| skill.description.clone()),
        source(&candidate.origin),
        path(candidate),
        candidate.dir.as_deref().and_then(link),
        own.and_then(|(_, read)| read.count()),
        if editable {
            wire::SkillAccess::Editable
        } else {
            wire::SkillAccess::ReadOnly
        },
        skill.map(|skill| !skill.disable_model_invocation),
        status,
    )
}

/// Answers `rho/skills/file/get` for the one of `found` that `list` gives
/// this `source` and `name`.
fn get(
    found: &Found,
    source: &wire::SkillSource,
    name: &str,
) -> Result<SkillsFileGetResponse, RpcError> {
    let candidate = found
        .iter()
        .map(|(candidate, _)| candidate)
        .find(|candidate| candidate.name == name && self::source(&candidate.origin) == *source)
        .ok_or_else(|| invalid(format!("there is no skill '{name}' there")))?;
    let Some(dir) = &candidate.dir else {
        let text = candidate.read.as_ref().map(|skill| skill.contents.as_str());
        let text = text.unwrap_or_default();
        return Ok(SkillsFileGetResponse::new(
            /*path*/ None,
            Some(text.to_owned()),
            folder::Snapshot::of_text(text).revision(),
            Vec::new(),
        ));
    };
    if let Err(Unusable::Escapes(message)) = &candidate.read {
        return Err(invalid(message.clone()));
    }
    let snapshot = folder::Snapshot::to_show(dir).map_err(|error| unreadable(dir, &error))?;
    Ok(SkillsFileGetResponse::new(
        path(candidate),
        snapshot.text().map(str::to_owned),
        snapshot.revision(),
        snapshot.files(),
    ))
}

fn source(origin: &Origin) -> wire::SkillSource {
    match origin {
        Origin::BuiltIn => wire::SkillSource::BuiltIn,
        Origin::User(folder) => wire::SkillSource::User {
            folder: match folder {
                UserFolder::Rho => wire::SkillFolder::Rho,
                UserFolder::Agents => wire::SkillFolder::Agents,
            },
        },
        Origin::Project(directory) => wire::SkillSource::Project {
            directory: shown(directory),
        },
        Origin::Plugin {
            plugin,
            scope,
            directory,
        } => wire::SkillSource::Plugin {
            plugin: plugin.clone(),
            scope: match scope {
                PluginScope::User => wire::PluginScope::User,
                PluginScope::Project => wire::PluginScope::Project,
            },
            directory: directory.clone(),
        },
    }
}

fn path(candidate: &Candidate) -> Option<PathBuf> {
    let dir = candidate.dir.as_deref()?;
    let path = without_verbatim_prefix(dir.join(SKILL_FILE));
    // JSON holds no other, and one would cost the whole answer.
    path.to_str().is_some().then_some(path)
}

/// Where the skill's folder `dir` leads when it is a link, or else its
/// `SKILL.md`. There for every link: a client asks before a delete by it.
fn link(dir: &Path) -> Option<PathBuf> {
    [dir.to_path_buf(), dir.join(SKILL_FILE)]
        .into_iter()
        .find(|path| path.is_symlink())
        .map(|path| shown(&link_destination(&path)))
}

#[cfg(test)]
#[path = "skills_tests.rs"]
mod tests;
