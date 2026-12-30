//! What discovery makes of every skill it comes across: used, overridden
//! and by which, or skipped and why. A session takes the used ones
//! ([`Found::into_used`]); `rho/skills/*` shows them all.

use std::{
    io,
    path::{Path, PathBuf},
};

use super::{builtin_skills, parse_skill, Skill, SkillSource};
use crate::{
    plugins::{state::same_location, PluginScope},
    workspace::ProjectTrusts,
};

/// The file that makes a folder a skill.
pub const SKILL_FILE: &str = "SKILL.md";

/// One skill discovery came across, before precedence.
#[derive(Clone, Debug)]
pub struct Candidate {
    /// What follows `$`; for one that cannot be used, its folder's name.
    pub name: String,
    pub origin: Origin,
    /// Its folder, a link there not resolved; `None` for a built-in one.
    pub dir: Option<PathBuf>,
    pub read: Result<Skill, Unusable>,
}

/// Where a [`Candidate`] was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    BuiltIn,
    User(UserFolder),
    /// In this `.agents/skills` of the project.
    Project(PathBuf),
    Plugin {
        plugin: String,
        scope: PluginScope,
        /// The skill's folder in the plugin's `skills`.
        directory: String,
    },
}

/// One of the two folders of the user's own skills, highest precedence
/// first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserFolder {
    Rho,
    Agents,
}

impl UserFolder {
    pub const ALL: [Self; 2] = [Self::Rho, Self::Agents];

    pub fn path(self, home: &Path) -> PathBuf {
        let [rho, agents] = crate::paths::user_skill_dirs(home);
        match self {
            Self::Rho => rho,
            Self::Agents => agents,
        }
    }
}

/// Why rho cannot use a [`Candidate`], in words for people.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unusable {
    Invalid(String),
    /// Its `SKILL.md` is outside its plugin, so rho does not read it.
    Escapes(String),
}

impl Unusable {
    pub(crate) fn message(&self) -> &str {
        match self {
            Self::Invalid(message) | Self::Escapes(message) => message,
        }
    }
}

/// What a session makes of a [`Candidate`].
#[derive(Clone, Copy, Debug)]
pub enum Standing<'a> {
    Used(&'a Skill),
    /// Another of the same name has precedence.
    Overridden {
        skill: &'a Skill,
        by: &'a Candidate,
    },
    Skipped(&'a str),
}

/// Every skill a session comes across.
pub struct Found {
    /// In precedence order.
    candidates: Vec<Candidate>,
    /// A user folder that is there and could not be read, whose skills are
    /// missing here.
    pub unread: Option<(PathBuf, io::Error)>,
}

impl Found {
    /// Those of `cwd`'s workspace and the user's. Project plugins' are
    /// included only under `trust`'s plugin trust.
    pub fn find(cwd: &Path, home: Option<&Path>, trust: ProjectTrusts) -> Self {
        let plugin_skills = crate::plugins::skills_by_precedence(cwd, home, trust);
        Self::with_plugin_skills(cwd, home, plugin_skills)
    }

    pub(crate) fn with_plugin_skills(
        cwd: &Path,
        home: Option<&Path>,
        plugin_skills: Vec<Candidate>,
    ) -> Self {
        let mut found = Self {
            candidates: builtin_skills()
                .into_iter()
                .map(|skill| Candidate {
                    name: skill.name.clone(),
                    origin: Origin::BuiltIn,
                    dir: None,
                    read: Ok(skill),
                })
                .collect(),
            unread: None,
        };
        let user = home.into_iter().flat_map(|home| {
            UserFolder::ALL.map(|folder| (Origin::User(folder), folder.path(home)))
        });
        let project = crate::workspace::project_ancestor_dirs(cwd)
            .into_iter()
            .rev()
            .map(|dir| dir.join(".agents").join("skills"))
            .map(|root| (Origin::Project(root.clone()), root));
        // One folder reached twice, as when the workspace is the home or one
        // user folder links to the other, is its first root's alone.
        let mut roots: Vec<PathBuf> = Vec::new();
        for (origin, root) in user.chain(project) {
            if roots.iter().any(|seen| same_location(seen, &root)) {
                continue;
            }
            found.read_root(&origin, &root);
            roots.push(root);
        }
        found.candidates.extend(plugin_skills);
        found
    }

    fn read_root(&mut self, origin: &Origin, root: &Path) {
        let names = match entry_names(root) {
            Ok(names) => names,
            Err(error) => {
                if matches!(origin, Origin::User(_)) {
                    self.unread.get_or_insert((root.to_path_buf(), error));
                }
                return;
            }
        };
        self.candidates.extend(names.into_iter().map(|name| {
            let dir = root.join(&name);
            Candidate {
                read: read_loose(&dir).map_err(Unusable::Invalid),
                name,
                origin: origin.clone(),
                dir: Some(dir),
            }
        }));
    }

    /// Each with what a session makes of it, in precedence order.
    pub fn iter(&self) -> impl Iterator<Item = (&Candidate, Standing<'_>)> {
        self.candidates.iter().map(|candidate| {
            let skill = match &candidate.read {
                Ok(skill) => skill,
                Err(unusable) => return (candidate, Standing::Skipped(unusable.message())),
            };
            let by = self
                .candidates
                .iter()
                .find(|other| other.read.is_ok() && other.name == candidate.name)
                .unwrap_or(candidate);
            let standing = if std::ptr::eq(by, candidate) {
                Standing::Used(skill)
            } else {
                Standing::Overridden { skill, by }
            };
            (candidate, standing)
        })
    }

    /// The skills a session uses, by name. The others are logged.
    pub(crate) fn into_used(self) -> Vec<Skill> {
        let used: Vec<bool> = self
            .iter()
            .map(|(candidate, standing)| match standing {
                Standing::Used(_) => true,
                Standing::Overridden { skill, by } => {
                    if let Ok(winner) = &by.read {
                        tracing::warn!(target: "rho_coding_agent::skills::found",
                            skill = %candidate.name,
                            selected = %winner.source,
                            ignored = %skill.source,
                            "duplicate skill name; keeping the higher-precedence source"
                        );
                    }
                    false
                }
                Standing::Skipped(error) => {
                    // The plugin report tells of a plugin's.
                    if let (Some(dir), false) = (
                        &candidate.dir,
                        matches!(candidate.origin, Origin::Plugin { .. }),
                    ) {
                        tracing::warn!(target: "rho_coding_agent::skills::found", skill = %dir.display(), error, "skipping invalid skill");
                    }
                    false
                }
            })
            .collect();
        let mut skills: Vec<Skill> = self
            .candidates
            .into_iter()
            .zip(used)
            .filter_map(|(candidate, used)| candidate.read.ok().filter(|_| used))
            .collect();
        // Sort after precedence so every presentation surface shares one order.
        skills.sort_by_key(|skill| skill.name.to_ascii_lowercase());
        skills
    }
}

/// The names of the entries of `root` discovery takes for skills, in name
/// order: folders, links to one, and links that lead nowhere. A hidden
/// folder without a `SKILL.md`, such as the `.git` of a dotfiles repository,
/// is none, nor is one whose name no path on this platform names. There are
/// none when `root` is missing.
pub fn entry_names(root: &Path) -> io::Result<Vec<String>> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let path = entry.path();
            path.is_dir() || (path.is_symlink() && !path.exists())
        })
        .filter_map(|entry| match entry.file_name().into_string() {
            Ok(name) => Some(name),
            Err(_) => {
                tracing::warn!(target: "rho_coding_agent::skills::found", skill = %entry.path().display(), "skipping a skill whose folder's name is not Unicode");
                None
            }
        })
        .filter(|name| {
            let opens_another = crate::paths::opens_another_entry(name.as_ref());
            if opens_another {
                tracing::warn!(target: "rho_coding_agent::skills::found", skill = %name, root = %root.display(), "skipping a skill whose folder's name Windows cannot open");
            }
            !opens_another
        })
        .filter(|name| {
            !name.starts_with('.') || root.join(name).join(SKILL_FILE).symlink_metadata().is_ok()
        })
        .collect();
    names.sort();
    Ok(names)
}

/// The skill in the folder `dir`, or why there is none.
fn read_loose(dir: &Path) -> Result<Skill, String> {
    let file = dir.join(SKILL_FILE);
    match std::fs::metadata(&file) {
        // Reading a pipe would wait for good.
        Ok(metadata) if !metadata.is_file() => return Err("SKILL.md is not a file".to_owned()),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(if !dir.exists() {
                "the link leads nowhere"
            } else if file.is_symlink() {
                "SKILL.md is a link that leads nowhere"
            } else {
                "the folder has no SKILL.md"
            }
            .to_owned())
        }
        Err(error) => return Err(format!("could not read SKILL.md: {error}")),
    }
    let contents = std::fs::read_to_string(&file)
        .map_err(|error| format!("could not read SKILL.md: {error}"))?;
    parse_skill(&contents, SkillSource::file(file.clone()), Some(&file))
        .map_err(|error| error.to_string())
}

#[cfg(test)]
#[path = "found_tests.rs"]
mod tests;
