use std::{
    io,
    path::{Path, PathBuf},
    process::Stdio,
};
#[derive(Debug)]
pub enum Error {
    NoGit(io::Error),
    Git(String),
    Io { path: PathBuf, error: io::Error },
}
/// git in `dir` as the person's own runs, less what names another repository.
pub fn as_the_persons(dir: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("git");
    for name in crate::git::LOCATION_ENV {
        command.env_remove(name);
    }
    // Its stdin is no terminal: git fails rather than asking for a
    // username or password.
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("-C")
        .arg(dir)
        .stdin(Stdio::null());
    command
}

/// Turns off what needs no look-up: the file watcher and hooks in files.
pub fn off(command: &mut tokio::process::Command) {
    command
        // Has `git config` read that one file alone.
        .env_remove("GIT_CONFIG")
        // Empty, as git before 2.36 takes `false` for a program's name.
        .args(["-c", "core.fsmonitor="])
        .args(["-c", "core.hooksPath=/dev/null"])
        // Checks each signature with a program.
        .args(["-c", "log.showSignature=false"]);
}

pub fn no_fetch(command: &mut tokio::process::Command) {
    // Git before 2.44 knows only the first.
    command
        .env("GIT_ALLOW_PROTOCOL", "none")
        .env("GIT_NO_LAZY_FETCH", "1");
}
/// Whether `folder`, canonical, is all of one repository's main checkout, which
/// needs nothing outside it: a worktree of it has what is in `folder` and no
/// more. Git says so, as a `.git` there can be no repository, or lead to
/// another one. A submodule and a linked worktree are none.
pub async fn is_whole_project(
    folder: &Path,
    canonicalize: fn(&Path) -> io::Result<PathBuf>,
) -> bool {
    let Ok(found) = checkout(folder, canonicalize).await else {
        return false;
    };
    found.root == folder
        && [&found.admin, &found.common]
            .into_iter()
            .all(|git_dir| git_dir.starts_with(folder))
}

pub struct Repository {
    pub root: PathBuf,
    pub admin: PathBuf,
    pub common: PathBuf,
}

pub async fn checkout(
    path: &Path,
    canonicalize: fn(&Path) -> io::Result<PathBuf>,
) -> Result<Repository, Error> {
    let args = [
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--absolute-git-dir",
        "--git-common-dir",
    ];
    let mut command = as_the_persons(path);
    off(&mut command);
    no_fetch(&mut command);
    let output = command.args(args).output().await.map_err(Error::NoGit)?;
    if !output.status.success() {
        return Err(Error::Git(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let paths = stdout.trim();
    let canonical = |path: &Path| {
        canonicalize(path).map_err(|error| Error::Io {
            path: path.to_owned(),
            error,
        })
    };
    let mut lines = paths.lines();
    let (Some(root), Some(admin), Some(common), None) =
        (lines.next(), lines.next(), lines.next(), lines.next())
    else {
        return Err(Error::Git(
            "git did not identify the checkout and repository".to_owned(),
        ));
    };
    Ok(Repository {
        root: canonical(Path::new(root))?,
        admin: canonical(Path::new(admin))?,
        common: canonical(Path::new(common))?,
    })
}
