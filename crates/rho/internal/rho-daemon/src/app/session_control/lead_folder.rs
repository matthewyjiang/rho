//! Where `new` starts a lead. A lead keeps its goal and standing rules in
//! `BRIEF.md` in its working directory, so two leads in one folder share
//! one brief. A lead started with no `workspace` gets a folder of its own
//! in the rho home's `leads`, named from its first prompt ([`slug`]), as
//! rho-ui gives the leads a person opens there; and a lead may not start
//! another in its own folder.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use rho_protocol::{ClientError, RpcError};

use super::{
    follow::{self, Via},
    params::NewParams,
    router::{Reached, Target},
    Caller, ControlError, DaemonError, Refusal, SessionControl,
};
use rho_sessions::agent::LEAD_AGENT_ID;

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
/// this machine and in no worktree, may leave `workspace` out, and only a
/// lead on this machine takes `projects`.
pub(super) fn asked<'a>(params: &'a NewParams, target: &Target) -> Result<Asked<'a>, ControlError> {
    let refused = |why: String| Err(ControlError::Invalid(why));
    if !params.projects.is_empty() && !is_lead(params) {
        return refused(format!("`projects` requires agent `{LEAD_AGENT_ID}`"));
    }
    if !params.projects.is_empty() && target.machine_name().is_some() {
        return refused("`projects` can only attach directories on this machine".to_owned());
    }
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
    if params.worktree.wanted() {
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
    /// both would keep their goal in its one `BRIEF.md`. In a worktree of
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
        if !is_lead(params) || params.worktree.wanted() {
            return Ok(());
        }
        // A starter that runs outside the daemon, as a foreground `rho run`
        // does, has no job there to tell its agent, so the folder it names
        // is taken as meant.
        let here = Reached::Local(&self.daemon)
            .jobs_of([starter.clone()])
            .await?
            .iter()
            .filter(|job| job.session.as_ref() == Some(starter))
            .any(|job| rho_other_agents::paths::same(&job.workspace, workspace));
        if !here
            || follow::agent(Via::of(&Reached::Local(&self.daemon)), starter)
                .await?
                .as_deref()
                != Some(LEAD_AGENT_ID)
        {
            return Ok(());
        }
        Err(ControlError::Invalid(format!(
            "{} is this lead's own folder: both leads would keep their goal in its one `BRIEF.md`; leave `workspace` out, and rho makes the new lead a folder of its own",
            workspace.display()
        )))
    }
}

/// The folder each lead a session starts gets, in the rho home's `leads`.
///
/// An implementor is the daemon's: it places and names the folders as
/// `rho/fs/make_folder` does, and records each it makes, so the folder of a
/// session dropped before it saved anything goes again. Every method blocks
/// on the file system.
pub(crate) trait LeadFolders: Send + Sync {
    /// `leads`, resolved as far as it exists, as grants name folders. It
    /// may not be made yet.
    fn root(&self) -> PathBuf;

    /// The folder [`Self::make`] would make now for `name`. Makes nothing.
    fn first_free(&self, name: &str) -> PathBuf;

    /// Makes the first of `name`, `name-2`, `name-3`, ... free in `leads`,
    /// itself made if missing, and answers it, resolved.
    fn make(&self, name: &str) -> Result<PathBuf, RpcError>;

    /// Removes `folder`, which it made; one that holds anything stays, and
    /// the call fails.
    fn remove_empty(&self, folder: &Path) -> Result<(), RpcError>;
}

/// The daemon's, which it hands over once, as it starts, as it does its
/// links (`crate::app::mesh::reach`).
static FOLDERS: OnceLock<Arc<dyn LeadFolders>> = OnceLock::new();

/// Hands session control the daemon's `folders`. One daemon per process; a
/// second one, as in tests, keeps the first's.
pub(crate) fn serve_lead_folders(folders: impl LeadFolders + 'static) {
    let _ = FOLDERS.set(Arc::new(folders));
}

/// A folder of a lead's own, not made yet.
pub(super) struct LeadFolder {
    name: String,
    /// Where it would be made now.
    proposed: PathBuf,
    folders: Arc<dyn LeadFolders>,
}

impl LeadFolder {
    /// The folder, named `name`, of a lead `caller` starts. Makes nothing.
    /// Refused for a session outside the daemon, which makes the folders.
    pub(super) fn propose(caller: &Caller, name: String) -> Result<Self, ControlError> {
        let folders = FOLDERS.get().ok_or_else(|| {
            ControlError::Invalid(
                "only the rho daemon makes a lead's folder, and this session runs outside it; name a folder as `workspace`".to_owned(),
            )
        })?;
        Self::propose_in(Arc::clone(folders), caller, name)
    }

    /// [`Self::propose`], in `folders`. Refused unless the caller's grant
    /// reaches the whole of `leads`, since whichever name is free when the
    /// folder is made must be one it reaches.
    fn propose_in(
        folders: Arc<dyn LeadFolders>,
        caller: &Caller,
        name: String,
    ) -> Result<Self, ControlError> {
        caller
            .grant
            .reach(&folders.root())
            .map_err(|refusal| match refusal {
                Refusal::Workspace {
                    holder,
                    workspace: leads,
                    allowed,
                } => Refusal::LeadFolder {
                    holder,
                    leads,
                    allowed,
                },
                other => other,
            })?;
        Ok(Self {
            proposed: folders.first_free(&name),
            name,
            folders,
        })
    }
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
            Self::LeadFolder(folder) => &folder.proposed,
        }
    }

    /// The workspace to open the session in, once a lead's folder is made.
    pub(super) async fn ready(self) -> Result<Ready, ControlError> {
        match self {
            Self::Named(path) => Ok(Ready {
                path,
                made_by: None,
            }),
            Self::LeadFolder(LeadFolder { name, folders, .. }) => {
                let making = Arc::clone(&folders);
                let made = tokio::task::spawn_blocking(move || {
                    let made = making
                        .make(&name)
                        .map_err(|error| ControlError::Folder(error.message))?;
                    // As the daemon records workspaces.
                    super::resolved(&made)
                })
                .await
                .map_err(|error| ControlError::Folder(error.to_string()))??;
                Ok(Ready {
                    path: made,
                    made_by: Some(folders),
                })
            }
        }
    }
}

/// A folder a session may open in.
pub(super) struct Ready {
    path: PathBuf,
    /// What made it, if this call did.
    made_by: Option<Arc<dyn LeadFolders>>,
}

impl Ready {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// Removes the folder if this call made it and the daemon answered that
    /// its session did not open, with `error`. After any other failure a
    /// session may be open in it. Best effort: the call fails with `error`
    /// either way.
    pub(super) async fn discard_unopened(self, error: &ControlError) {
        let ControlError::Daemon(DaemonError::Request(ClientError::Rpc { .. })) = error else {
            return;
        };
        let Self {
            path,
            made_by: Some(folders),
        } = self
        else {
            return;
        };
        let removing = tokio::task::spawn_blocking(move || {
            if let Err(error) = folders.remove_empty(&path) {
                tracing::warn!(target: "rho_coding_agent::app::session_control::lead_folder", folder = %path.display(), %error, "could not remove the folder of a lead that did not start");
            }
        });
        // It fails only if the removal panicked.
        let _ = removing.await;
    }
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
