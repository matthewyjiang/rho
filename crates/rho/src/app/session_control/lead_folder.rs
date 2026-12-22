//! Where `new` starts a lead. A lead keeps its goal and decisions in
//! `brief.md` in its working directory, so two leads in one folder share
//! one brief. A lead started with no `workspace` gets a folder of its own
//! in the rho home's `leads`, named from its first prompt ([`slug`]), as
//! rho-ui gives the leads a person opens there; and a lead may not start
//! another in its own folder.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use rho_protocol::RpcError;

use super::{
    follow::{self, Via},
    params::NewParams,
    place_of,
    router::{Reached, Target},
    Caller, ControlError, Refusal, SessionControl,
};
use crate::{agent::LEAD_AGENT_ID, caller_context::Workspaces};

/// The longest a folder name runs, in characters, before [`slug`] cuts it
/// at a word: about six words, which a terminal's listing and a sidebar
/// show whole. A choice for reading, not a limit of any file system.
const SLUG_CHARS: usize = 40;

/// A lead's folder name when its first prompt has no ASCII letter or digit.
const NO_SLUG: &str = "lead";

/// Where a `new` call asks its session to work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Asked<'a> {
    /// In the folder it names.
    Named(&'a Path),
    /// In a folder of the lead's own, to be made, named this or with `-2`,
    /// `-3`, ... after it when that is taken.
    LeadFolder(String),
}

/// Where `params` asks its session to work, on `target`. Only a lead, on
/// this machine and in no worktree, may leave `workspace` out.
pub(super) fn asked<'a>(params: &'a NewParams, target: &Target) -> Result<Asked<'a>, ControlError> {
    let refused = |why: String| Err(ControlError::Invalid(why));
    if let Some(workspace) = &params.workspace {
        return Ok(Asked::Named(workspace));
    }
    if !is_lead(params) {
        return refused(format!(
            "`new` needs `workspace`, an absolute path to an existing directory; only the `{LEAD_AGENT_ID}` agent may leave it out"
        ));
    }
    if let Some(machine) = target.machine_name() {
        return refused(format!(
            "rho makes a lead's folder only on this machine; name a folder on {machine} as `workspace`"
        ));
    }
    if params.worktree {
        return refused(
            "`worktree` needs `workspace`, the repository to add the worktree from; leave `worktree` out for a lead to get a folder of its own".to_owned(),
        );
    }
    Ok(Asked::LeadFolder(slug(&params.prompt)))
}

/// Whether `params` starts a lead.
fn is_lead(params: &NewParams) -> bool {
    params.agent.as_deref() == Some(LEAD_AGENT_ID)
}

impl SessionControl {
    /// Refuses a lead that a lead starts in its own folder, `workspace`:
    /// both would keep their goal in its one `brief.md`. In a worktree of
    /// it, the new lead has a checkout of its own.
    pub(super) async fn keep_briefs_apart(
        &self,
        caller: &Caller,
        params: &NewParams,
        workspace: &Path,
    ) -> Result<(), ControlError> {
        let Some(starter) = &caller.session else {
            return Ok(());
        };
        if !is_lead(params) || params.worktree {
            return Ok(());
        }
        let here = Reached::Local(&self.daemon);
        if place_of(&here, starter).await?.workspace != workspace
            || follow::agent(Via::of(&here), starter).await?.as_deref() != Some(LEAD_AGENT_ID)
        {
            return Ok(());
        }
        Err(ControlError::Invalid(format!(
            "{} is this lead's own folder: both leads would keep their goal in its one `brief.md`; leave `workspace` out, and rho makes the new lead a folder of its own",
            workspace.display()
        )))
    }
}

/// Makes and removes the leads' folders.
///
/// An implementor is the daemon's: it records each folder it makes, so the
/// folder of a session dropped before it saved anything goes again. Both
/// methods block.
pub(crate) trait FolderMaker: Send + Sync {
    /// Makes the first of `name`, `name-2`, `name-3`, ... free in `parent`,
    /// itself made if missing, and answers it, resolved.
    fn make(&self, parent: &Path, name: &str) -> Result<PathBuf, RpcError>;

    /// Removes `folder`, which it made; one that holds anything stays, and
    /// the call fails.
    fn remove_empty(&self, folder: &Path) -> Result<(), RpcError>;
}

/// Where the daemon makes a folder for each lead a session starts. It hands
/// this over once, as it starts ([`Self::serve`]), as it does its links
/// (`crate::app::mesh::reach`).
#[derive(Clone)]
pub(crate) struct LeadFolders {
    /// The rho home's `leads`, which may not be made yet.
    leads: PathBuf,
    maker: Arc<dyn FolderMaker>,
}

/// The daemon's, once it handed it over.
static FOLDERS: OnceLock<LeadFolders> = OnceLock::new();

impl LeadFolders {
    pub(crate) fn new(rho_home: &Path, maker: impl FolderMaker + 'static) -> Self {
        Self {
            leads: rho_home.join("leads"),
            maker: Arc::new(maker),
        }
    }

    /// Hands them to session control. One daemon per process; a second one,
    /// as in tests, keeps the first's.
    pub(crate) fn serve(self) {
        let _ = FOLDERS.set(self);
    }

    /// The daemon's, which a session run outside it has none of.
    pub(super) fn get() -> Result<&'static Self, ControlError> {
        FOLDERS.get().ok_or_else(|| {
            ControlError::Invalid(
                "only the rho daemon makes a lead's folder, and this session runs outside it; name a folder as `workspace`".to_owned(),
            )
        })
    }

    /// The folder a lead `caller` starts would get, named `name`. Makes
    /// nothing. Refused unless the caller's grant reaches the whole of
    /// `leads`, since whichever name is free when the folder is made must
    /// be one it reaches.
    pub(super) fn propose(
        &self,
        caller: &Caller,
        name: String,
    ) -> Result<LeadFolder, ControlError> {
        let leads = self.resolved();
        if let (Err(_), Workspaces::Only(allowed)) =
            (caller.grant.reach(&leads), &caller.grant.scope.workspaces)
        {
            return Err(Refusal::LeadFolder {
                holder: caller.grant.holder.clone(),
                leads,
                allowed: allowed.clone(),
            }
            .into());
        }
        Ok(LeadFolder {
            path: proposed(&leads, &name),
            leads,
            name,
            maker: Arc::clone(&self.maker),
        })
    }

    /// `leads` with its symlinks resolved, or while it is not made, those
    /// of the rho home, as grants name folders.
    fn resolved(&self) -> PathBuf {
        let canonical = |path: &Path| path.canonicalize().ok();
        canonical(&self.leads)
            .or_else(|| Some(canonical(self.leads.parent()?)?.join(self.leads.file_name()?)))
            .unwrap_or_else(|| self.leads.clone())
    }
}

/// A folder of a lead's own, not made yet.
pub(super) struct LeadFolder {
    /// Where it would be made now.
    path: PathBuf,
    leads: PathBuf,
    name: String,
    maker: Arc<dyn FolderMaker>,
}

/// Where a checked `new` starts its session.
pub(super) enum NewWorkspace {
    /// The folder the call named, canonical on this machine; on another, as
    /// named, which that machine canonicalizes.
    Named(PathBuf),
    /// A lead's own folder, to be made.
    LeadFolder(LeadFolder),
}

impl NewWorkspace {
    /// The workspace, for an approval to name.
    pub(super) fn path(&self) -> &Path {
        match self {
            Self::Named(path) => path,
            Self::LeadFolder(folder) => &folder.path,
        }
    }

    /// The workspace to open the session in, once a lead's folder is made.
    pub(super) async fn ready(self) -> Result<Ready, ControlError> {
        match self {
            Self::Named(path) => Ok(Ready {
                path,
                made_by: None,
            }),
            Self::LeadFolder(LeadFolder {
                leads, name, maker, ..
            }) => {
                let making = Arc::clone(&maker);
                let made = tokio::task::spawn_blocking(move || {
                    let made = making
                        .make(&leads, &name)
                        .map_err(|error| ControlError::Folder(error.message))?;
                    // As the daemon records workspaces.
                    super::canonical(&made)
                })
                .await
                .map_err(|error| ControlError::Folder(error.to_string()))??;
                Ok(Ready {
                    path: made,
                    made_by: Some(maker),
                })
            }
        }
    }
}

/// A folder a session may open in.
pub(super) struct Ready {
    path: PathBuf,
    /// What made it, if this call did.
    made_by: Option<Arc<dyn FolderMaker>>,
}

impl Ready {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// Removes the folder if this call made it, as its session did not
    /// open. Best effort: the call fails for the open's reason either way.
    pub(super) async fn discard(self) {
        let Self {
            path,
            made_by: Some(maker),
        } = self
        else {
            return;
        };
        let removed = tokio::task::spawn_blocking(move || {
            maker.remove_empty(&path).map_err(|error| (path, error))
        })
        .await;
        if let Ok(Err((path, error))) = removed {
            tracing::warn!(folder = %path.display(), %error, "could not remove the folder of a lead that did not start");
        }
    }
}

/// The first of `name`, `name-2`, `name-3`, ... that nothing holds in
/// `leads`, which an approval shows. Making the folder may still pass over
/// it for a later one, if something takes it meanwhile.
fn proposed(leads: &Path, name: &str) -> PathBuf {
    let mut folder = leads.join(name);
    let mut n = 2_u32;
    // Anything there takes a name, a dangling symlink included.
    while folder.symlink_metadata().is_ok() {
        folder = leads.join(format!("{name}-{n}"));
        n += 1;
    }
    folder
}

/// A lead's folder name from its first prompt, `text`: its runs of ASCII
/// letters and digits, lowercased, joined by `-`, as many whole as fit in
/// [`SLUG_CHARS`]. A first run longer than that is cut; with none, it is
/// [`NO_SLUG`]. rho-ui names the leads a person opens by the same rule
/// (`slug` in its `no_project.rs`), so keep the two alike.
fn slug(text: &str) -> String {
    let mut slug = String::new();
    let words = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty());
    for word in words {
        if slug.is_empty() && word.len() > SLUG_CHARS {
            // ASCII, so a byte is a character.
            slug = word[..SLUG_CHARS].to_ascii_lowercase();
            break;
        }
        let joined = if slug.is_empty() { 0 } else { slug.len() + 1 };
        if joined + word.len() > SLUG_CHARS {
            break;
        }
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(&word.to_ascii_lowercase());
    }
    if slug.is_empty() {
        NO_SLUG.to_owned()
    } else {
        slug
    }
}

#[cfg(test)]
#[path = "lead_folder_tests.rs"]
mod tests;
