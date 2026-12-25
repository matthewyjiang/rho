//! Adding a worktree, with the programs it may start ([`Programs`]).

use std::{
    ffi::{OsStr, OsString},
    fmt,
    path::{Path, PathBuf},
};

use rho_sdk::CancellationToken;

use super::{
    cut_short::until_stopped,
    present,
    programs::{as_the_persons, command, off, Programs},
    ran,
    settings::Without,
    succeeded, Ran, WorktreeError,
};
use crate::{
    control_chars::{escape_controls, LineBreaks},
    process_tree::{supervised_output, LeftRunning},
};

/// Held while a worktree is added only to read its settings, and goes again.
/// Git fails now and then when one is added while another goes; with this it
/// didn't in 6400 times, eight at once, and failed in 40 of them when each only
/// added one.
static READING_SETTINGS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What a new worktree has checked out.
#[derive(Clone, Debug)]
pub(super) enum Target {
    /// The branch `name`, made for it at `start`.
    NewBranch { name: String, start: String },
    /// A branch that is there.
    Branch(String),
    /// A commit alone.
    Detached(String),
}

impl Target {
    /// What `git worktree add` takes for one at `path`.
    fn args(&self, path: &Path) -> Vec<OsString> {
        let path = path.as_os_str().to_owned();
        match self {
            Self::NewBranch { name, start } => vec!["-b".into(), name.into(), path, start.into()],
            Self::Branch(name) => vec![path, name.into()],
            Self::Detached(commit) => vec!["--detach".into(), path, commit.into()],
        }
    }
}

/// A `git worktree add` in the works.
#[derive(Debug)]
pub(super) struct Adding<'a> {
    /// Where git runs, and the Git directory it is told, if any.
    pub(super) dir: &'a Path,
    pub(super) git_dir: Option<&'a Path>,
    /// Settings for a git that starts the repository's own hooks.
    pub(super) settings: Vec<OsString>,
    pub(super) path: &'a Path,
    pub(super) target: Target,
    /// Why git keeps it locked from the start, if it does.
    pub(super) locked: Option<&'a str>,
    /// Once this daemon stops, if one adds it, git ends with the hook it runs,
    /// and adding fails as [`WorktreeError::Stopping`]. What git had made of the
    /// worktree is then the caller's to undo.
    pub(super) stopping: Option<&'a CancellationToken>,
    /// What the person runs to add it themselves.
    pub(super) by_hand: ByHand,
}

/// Whether the repository's own `post-checkout` hook, if it has one, ran for a
/// new worktree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hook {
    RanIfAny,
    Skipped,
}

impl Adding<'_> {
    /// Adds the worktree, with whose `programs` git may start. Nothing is left
    /// of one that needs another, nor the branch made for it. One whose hook
    /// failed stays, as git leaves it: someone may have worked there.
    pub(super) async fn add(self, programs: Programs) -> Result<Hook, WorktreeError> {
        if programs == Programs::Repositorys {
            let mut command = as_the_persons(self.dir);
            command
                .args(&self.settings)
                .args(self.args(None, &self.target));
            return self.run(command).await.map(|()| Hook::RanIfAny);
        }
        // Twice. Only in the new worktree does git say which settings hold
        // there, such as those for its branch alone, so the first one has no
        // files and goes again.
        let first = self.args(Some("--no-checkout"), &self.target);
        let alone = READING_SETTINGS.lock().await;
        // The branch may be someone else's when this fails.
        self.run(command(self.dir, first).await?).await?;
        let read = self.read_and_remove().await;
        drop(alone);
        let added = match read {
            Ok(settings) => self.add_again(settings).await,
            Err(error) => Err(error),
        };
        match added {
            Ok(hook) => {
                if hook == Hook::Skipped {
                    tracing::info!(path = %self.path.display(), "did not run the repository's own post-checkout hook in a new worktree");
                }
                Ok(hook)
            }
            Err(error) => {
                if let Err(left) = self.remove_branch_of_none().await {
                    tracing::warn!(path = %self.path.display(), error = %left, "could not delete the branch of a worktree git did not add");
                }
                Err(error)
            }
        }
    }

    /// Reads the settings with the worktree that has no files, which goes again.
    async fn read_and_remove(&self) -> Result<Settings, WorktreeError> {
        let read = self.read_settings().await;
        // Twice, as it may be locked. Nothing but this git was in it.
        let remove = ["worktree", "remove", "--force", "--force"].map(OsString::from);
        let remove = self.told().into_iter().chain(remove);
        let remove = remove.chain([self.path.into()]);
        succeeded(self.dir, "worktree remove", remove).await?;
        read
    }

    /// Adds it with its files in place of the one without. It is git's own from
    /// start to end, so the person's hook sees a new worktree.
    async fn add_again(&self, settings: Settings) -> Result<Hook, WorktreeError> {
        let Settings {
            here,
            there,
            has_hook,
        } = settings;
        let mut second = as_the_persons(self.dir);
        off(&mut second);
        there.apply(&mut second);
        // Git checks out by the settings there, but starts the hook by those
        // here.
        here.only_these_hooks(&mut second);
        let target = match &self.target {
            Target::NewBranch { name, .. } => &Target::Branch(name.clone()),
            made @ (Target::Branch(_) | Target::Detached(_)) => made,
        };
        // In English, which `lacked` reads, and not by `LC_ALL`, which the
        // person's own filters go by.
        second
            .env("LANGUAGE", "en")
            .args(self.args(Some("--quiet"), target));
        let Err(error) = self.run(second).await else {
            return Ok(match has_hook {
                true => Hook::Skipped,
                false => Hook::RanIfAny,
            });
        };
        let WorktreeError::Git { detail, .. } = &error else {
            return Err(error);
        };
        let Some(programs) = there.lacked(detail) else {
            return Err(error);
        };
        // Not for whoever reads the refusal: it has names of files, and what
        // the repository's programs say. Nor is a command that hides something.
        tracing::info!(path = %self.path.display(), %detail, by_hand = %self.by_hand.command, "did not add a worktree whose files need a program of the repository's own");
        Err(WorktreeError::NeedsPrograms(Box::new(NeedsPrograms {
            repository: self.dir.to_owned(),
            programs,
            has_hook,
            by_hand: self.by_hand.clone(),
        })))
    }

    /// Reads the settings where git runs and in the new worktree.
    async fn read_settings(&self) -> Result<Settings, WorktreeError> {
        let here = Without::read(self.dir, &self.told()).await?;
        let there = Without::read(self.path, &[]).await?;
        let has_hook = here.names_hook
            || there.names_hook
            || (!here.persons_hooks && self.has_hook_file().await);
        Ok(Settings {
            here,
            there,
            has_hook,
        })
    }

    /// Whether there is a program where git looks for a `post-checkout` hook
    /// with the repository's own settings. Only for what is said, so that it
    /// can't tell is no error.
    async fn has_hook_file(&self) -> bool {
        let mut path = as_the_persons(self.dir);
        path.args(&self.settings).args(self.told()).args([
            "rev-parse",
            "--git-path",
            "hooks/post-checkout",
        ]);
        match path.output().await.map(|output| ran(&output)) {
            // A relative one is from where git runs, not from the worktree.
            Ok(Ran::Succeeded(hook)) => is_program(&self.dir.join(hook)),
            Ok(Ran::Failed { .. }) | Err(_) => false,
        }
    }

    /// Deletes the branch made for a worktree that isn't there: git takes one
    /// away itself whose files it could not check out, and keeps the branch.
    async fn remove_branch_of_none(&self) -> Result<(), WorktreeError> {
        let Target::NewBranch { name, .. } = &self.target else {
            return Ok(());
        };
        if present(self.path)? {
            return Ok(());
        }
        let delete = ["branch", "-D", name].map(OsString::from);
        succeeded(self.dir, "branch -D", self.told().into_iter().chain(delete))
            .await
            .map(drop)
    }

    /// The arguments for a `git worktree add` of `target`, with `option`.
    fn args(&self, option: Option<&str>, target: &Target) -> Vec<OsString> {
        let mut args = self.told();
        args.extend(["worktree", "add"].map(OsString::from));
        args.extend(option.map(OsString::from));
        if let Some(reason) = self.locked {
            args.extend(["--lock", "--reason", reason].map(OsString::from));
        }
        args.extend(target.args(self.path));
        args
    }

    fn told(&self) -> Vec<OsString> {
        match self.git_dir {
            Some(git_dir) => vec!["--git-dir".into(), git_dir.into()],
            None => Vec::new(),
        }
    }

    async fn run(&self, mut command: tokio::process::Command) -> Result<(), WorktreeError> {
        // Where rho can't see on which folder a git works, on Windows, git and
        // what its hook started end with this daemon.
        let output = match self.stopping {
            Some(stopping) => {
                #[cfg(unix)]
                let left_running = LeftRunning::Stays;
                #[cfg(not(unix))]
                let left_running = LeftRunning::Ends;
                until_stopped(&mut command, left_running, stopping).await?
            }
            None => match cfg!(windows) {
                true => supervised_output(&mut command).await,
                // In the caller's process group, so that a terminal's Ctrl+C
                // reaches git too.
                false => command.output().await,
            }
            .map_err(WorktreeError::NoGit)?,
        };
        match ran(&output) {
            Ran::Succeeded(_) => Ok(()),
            Ran::Failed { stderr, .. } => Err(WorktreeError::Git {
                action: format!("worktree add {}", self.path.display()),
                repository: self.dir.to_owned(),
                detail: stderr,
            }),
        }
    }
}

/// What [`Adding::add_again`] goes by.
struct Settings {
    /// Where git runs.
    here: Without,
    /// In the new worktree.
    there: Without,
    /// Whether the repository has a `post-checkout` hook of its own.
    has_hook: bool,
}

#[cfg(unix)]
fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path)
        .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_program(path: &Path) -> bool {
    path.is_file()
}

/// How a person adds a worktree themselves, which starts every program its
/// repository names.
#[derive(Clone, Debug)]
pub(super) struct ByHand {
    pub(super) command: String,
    then: Then,
}

/// What a person does once the worktree is there.
#[derive(Clone, Copy, Debug)]
enum Then {
    /// Open a session in it.
    Open,
    /// Open the session it is of.
    Reopen,
}

/// Why rho did not add a worktree: checking out its files runs programs that
/// only the repository's own settings name.
#[derive(Debug)]
pub(crate) struct NeedsPrograms {
    pub(crate) repository: PathBuf,
    /// Them, for a sentence.
    pub(crate) programs: String,
    /// Whether adding it by hand runs a hook of the repository's too.
    pub(crate) has_hook: bool,
    pub(super) by_hand: ByHand,
}

impl NeedsPrograms {
    /// The command with which a person adds one themselves; none, but in the
    /// log, when a message can't show it as it is.
    pub(crate) fn by_hand(&self) -> Option<&str> {
        let command = &self.by_hand.command;
        let is_plain = escape_controls(command, LineBreaks::Escape) == *command;
        (is_plain && !command.contains('`')).then_some(command)
    }
}

impl std::error::Error for NeedsPrograms {}

impl fmt::Display for NeedsPrograms {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            repository,
            programs,
            has_hook,
            by_hand: ByHand { then, .. },
        } = self;
        let hooks = match has_hook {
            true => ", which also runs the repository's own hooks",
            false => "",
        };
        let then = match then {
            Then::Open => "open a session there",
            Then::Reopen => "open the session again",
        };
        let repository = repository.display().to_string();
        write!(
            formatter,
            "checking out {} runs {programs}, which only the repository's own git settings name, \
             and rho doesn't start that by itself. To allow it for one worktree, run ",
            escape_controls(&repository, LineBreaks::Escape)
        )?;
        match self.by_hand() {
            Some(command) => write!(formatter, "`{command}`")?,
            None => write!(formatter, "the command in rho's log")?,
        }
        write!(formatter, " yourself{hooks}, then {then}.")
    }
}

impl ByHand {
    /// A new one, beside `checkout`, instead of one on the new `branch`.
    pub(super) fn beside(checkout: &Path, branch: &str) -> Self {
        let name = branch.rsplit('/').next().unwrap_or(branch);
        let path = checkout.parent().unwrap_or(checkout).join(name);
        let args = [OsStr::new("-b"), name.as_ref(), path.as_os_str()];
        Self {
            command: Self::command(checkout, args),
            then: Then::Open,
        }
    }

    /// The one a session had, back at `path` with `target`.
    pub(super) fn back(repository: &Path, path: &Path, target: &Target) -> Self {
        let args = target.args(path);
        Self {
            command: Self::command(repository, args.iter().map(OsString::as_os_str)),
            then: Then::Reopen,
        }
    }

    fn command<'a>(repository: &'a Path, args: impl IntoIterator<Item = &'a OsStr>) -> String {
        let git = ["git".as_ref(), "-C".as_ref(), repository.as_os_str()];
        let words = git.into_iter().chain(["worktree".as_ref(), "add".as_ref()]);
        let quoted = words
            .chain(args)
            .map(|word| shell_words::quote(&word.to_string_lossy()).into_owned());
        quoted.collect::<Vec<_>>().join(" ")
    }
}
