//! What a search or read may see, and which places a scope stands for.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    folder_check::{self, Presence},
    index,
    search_dates::Period,
    workspace_scope::Workspace,
};
use rho_bot::paths::{bot_address, BotPlace, BotRoot};

/// The `files.bot` value shared by one bot's channels. Preserve legacy rows.
pub(super) fn channel_key(root: BotRoot) -> String {
    match root {
        BotRoot::Legacy => "channel".to_owned(),
        BotRoot::Named(id) => format!("channel:{id}"),
    }
}

/// Which transcripts a search or read may see. Every scope except `Current`
/// excludes the current session, whose recent turns are usually still in context.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    Repo,
    Worktree,
    All,
    /// Only the current session, e.g. to recover turns compaction summarized
    /// away, and for one in a bot's channel also that bot's Rho chat.
    Current,
}

impl Scope {
    /// What a read that names no scope sees.
    pub(super) fn every_session() -> Self {
        Self::All
    }
}

/// The session that searches.
#[derive(Clone, Copy, Debug)]
pub struct Caller<'a> {
    pub id: &'a str,
    pub cwd: &'a Path,
    /// Its additional workspace directories.
    pub added_dirs: &'a [PathBuf],
    /// The Rho chat of the bot it answers for in a channel, which counts as
    /// its own conversation (`Current`).
    pub bot_chat: Option<&'a str>,
}

/// Whose search or read it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reader {
    Session,
    /// A private chat, which reads its own channels too.
    BotChat(BotRoot),
    /// A session of a linked machine.
    Linked,
}

impl Reader {
    pub fn of(root: &Path, cwd: &Path) -> Self {
        match rho_other_agents::paths::home_of(root).and_then(|home| bot_address(cwd, home)) {
            Some((bot, BotPlace::Chat)) => Self::BotChat(bot),
            Some((_, BotPlace::Channel(_))) | None => Self::Session,
        }
    }

    /// SQL predicate over `files f`: the sessions of a person's that it may
    /// find besides its own.
    pub fn finds(self) -> String {
        match self {
            Self::Session | Self::Linked => "f.person_facing and f.bot is null".to_owned(),
            Self::BotChat(bot) => {
                // Only a typed UUID or the fixed legacy key, never a caller's text.
                let key = channel_key(bot);
                format!("f.person_facing and (f.bot is null or f.bot='{key}')")
            }
        }
    }

    /// The scope a call with `scope` has. The chat's folder is in no
    /// repository, so it looks in all where another session keeps to its own.
    pub fn scope(self, scope: Scope) -> Scope {
        match (self, scope) {
            (Self::BotChat(_), Scope::Repo | Scope::Worktree) => Scope::All,
            _ => scope,
        }
    }
}

/// The machines a search covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Machines {
    Here,
    /// This one and every linked one.
    Every,
    /// The linked machine a call names, or this one by its name.
    Named(String),
}

impl Machines {
    /// Those a search covers that names none, from a session in `cwd` whose
    /// history is in `root`. This alone decides it.
    pub fn by_default(root: &Path, cwd: &Path) -> Self {
        match Reader::of(root, cwd) {
            Reader::Session | Reader::Linked => Self::Here,
            Reader::BotChat(_) => Self::Every,
        }
    }
}

/// The places the caller's scopes stand for.
pub(super) struct Places {
    /// The session root they are looked up in.
    pub root: PathBuf,
    pub reader: Reader,
    /// See [`Caller::bot_chat`].
    pub bot_chat: Option<String>,
    /// The caller's own folder, which `Worktree` means.
    pub own: Workspace,
    /// What `Repo` means, one for each [`Workspace::repo`]: the caller's own,
    /// then the `added` ones.
    pub repos: Vec<Workspace>,
    added: Added,
}

/// Whose repositories [`Places::repos`] names beside the caller's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Added {
    /// Those of the caller's additional directories.
    Own,
    /// Those of a session that started the caller, directly or not.
    Starter,
}

/// Where a search that found nothing looked, and what would look further.
#[derive(Debug, Serialize)]
pub(super) struct Searched {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    searched: Vec<String>,
    hint: String,
}

/// Added to the hint of a search limited to dates.
const WITHOUT_DATES: &str = "a search without dates is wider";

impl Searched {
    /// For a search of `period` that no other scope is wider than.
    pub fn in_period(period: Option<Period>) -> Option<Self> {
        period.map(|_| Self {
            searched: Vec::new(),
            hint: WITHOUT_DATES.to_owned(),
        })
    }
}

impl Places {
    /// The places for a call with `scope` in session root `root`. Only
    /// `Repo` looks beyond the caller's folder: at the repositories its
    /// additional directories are in and, when neither they nor the folder
    /// are in any, at those of the nearest session up its starters that has
    /// one. An orchestrator in a folder of its own thus finds the work of
    /// its lead's repositories.
    pub fn resolve(
        root: &Path,
        caller: Caller<'_>,
        reader: Reader,
        scope: Scope,
    ) -> anyhow::Result<Self> {
        let own = Workspace::resolve(caller.cwd);
        let mut added = Added::Own;
        let mut repos = vec![own.clone()];
        if scope == Scope::Repo {
            let mut found = repositories(caller.added_dirs);
            if found.is_empty() && !own.is_git() {
                found = starters_repositories(root, caller.id)?;
                if !found.is_empty() {
                    added = Added::Starter;
                }
            }
            for place in found {
                if repos.iter().all(|known| known.repo != place.repo) {
                    repos.push(place);
                }
            }
        }
        Ok(Self {
            root: root.to_path_buf(),
            reader,
            bot_chat: caller.bot_chat.map(str::to_owned),
            own,
            repos,
            added,
        })
    }

    /// For what a linked machine asks: every person's session here but the
    /// bot's, from no folder of this machine.
    pub fn for_linked(root: &Path) -> Self {
        let nowhere = Workspace {
            worktree: PathBuf::new(),
            repo: PathBuf::new(),
        };
        Self {
            root: root.to_path_buf(),
            reader: Reader::Linked,
            bot_chat: None,
            own: nowhere,
            repos: Vec::new(),
            added: Added::Own,
        }
    }

    /// What to say when a search of `scope`, limited to `period`, found
    /// nothing, so that it isn't taken for "never discussed"; `None` when no
    /// search is wider.
    pub fn searched(&self, scope: Scope, period: Option<Period>) -> Option<Searched> {
        let shown = |place: &Path| {
            rho_other_agents::paths::display(&rho_other_agents::paths::without_verbatim_prefix(
                place.to_path_buf(),
            ))
        };
        let (searched, hint) = match scope {
            Scope::Repo => (
                self.repos
                    .iter()
                    .map(|place| match place.repo.parent() {
                        Some(checkout) if place.repo.ends_with(".git") => shown(checkout),
                        // A submodule's or a bare repository's Git folder is
                        // no folder a session works in.
                        _ => shown(&place.worktree),
                    })
                    .collect(),
                match self.added {
                    Added::Starter => {
                        "repositories of the session that started this one; scope `all` is wider"
                    }
                    Added::Own => "scope `all` is wider",
                },
            ),
            Scope::Worktree => (vec![shown(&self.own.worktree)], "scope `all` is wider"),
            Scope::All | Scope::Current => return Searched::in_period(period),
        };
        let hint = match period {
            Some(_) => format!("{hint}; {WITHOUT_DATES}"),
            None => hint.to_owned(),
        };
        Some(Searched { searched, hint })
    }
}

/// The repositories `folders` are in. A folder that is gone, or whose disk
/// doesn't answer, counts as in none.
fn repositories(folders: &[PathBuf]) -> Vec<Workspace> {
    let looked = folder_check::look(folders.iter().map(PathBuf::as_path));
    folders
        .iter()
        .filter(|folder| looked.presence(folder) == Presence::Here)
        .map(|folder| Workspace::resolve(folder))
        .filter(Workspace::is_git)
        .collect()
}

/// The repositories of the nearest session that started session `id`,
/// directly or not, and works in one, going by its folder and additional
/// directories as the index has them now.
fn starters_repositories(root: &Path, id: &str) -> anyhow::Result<Vec<Workspace>> {
    let mut seen = HashSet::from([id.to_owned()]);
    let mut starter = index::workplace(root, id)?.and_then(|caller| caller.starter);
    // A session seen before means the starters run in a circle.
    while let Some(id) = starter.filter(|id| seen.insert(id.clone())) {
        let Some(workplace) = index::workplace(root, &id)? else {
            break;
        };
        let mut folders = vec![workplace.cwd];
        folders.extend(workplace.added_dirs);
        let found = repositories(&folders);
        if !found.is_empty() {
            return Ok(found);
        }
        starter = workplace.starter;
    }
    Ok(Vec::new())
}

#[cfg(test)]
#[path = "search_scope_tests.rs"]
mod tests;
