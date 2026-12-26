//! Repositories whose git commands a test holds at a step until it lets them
//! go on, or never does.

use std::path::{Path, PathBuf};

use crate::git::test_git::git;

/// A folder in no repository holding a repository at each of `folders`,
/// with one commit on `main` unless it is in `empty`.
pub(crate) fn folder_of_repositories(home: &Path, folders: &[&str], empty: &[&str]) -> PathBuf {
    let workspace = home.join("work");
    for folder in folders {
        let repository = workspace.join(folder);
        std::fs::create_dir_all(&repository).unwrap();
        git(&repository, &["init", "--quiet", "--initial-branch=main"]);
        if !empty.contains(folder) {
            std::fs::write(repository.join("shared.txt"), *folder).unwrap();
            git(&repository, &["add", "."]);
            git(&repository, &["commit", "--quiet", "-m", "base"]);
        }
    }
    crate::paths::canonicalize(&workspace).unwrap()
}

/// Has git run `script` in each worktree of `repository` it adds.
#[cfg(unix)]
pub(crate) fn post_checkout(repository: &Path, script: &str) {
    let hook = repository.join(".git/hooks/post-checkout");
    executable(&hook, script);
}

#[cfg(unix)]
pub(crate) fn executable(path: &Path, script: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    crate::executable::write_program(path, &format!("#!/bin/sh\n{script}\n"));
}

/// How many worktrees `repository` knows, its own checkout included.
pub(crate) fn worktrees(repository: &Path) -> usize {
    let listed = git(repository, &["worktree", "list", "--porcelain"]);
    listed.matches("worktree ").count()
}

pub(crate) fn path_str(path: &Path) -> &str {
    path.to_str().unwrap()
}

#[cfg(unix)]
pub(crate) fn fifo(path: &Path) {
    let made = std::process::Command::new("mkfifo").arg(path).status();
    assert!(made.unwrap().success());
}

/// A hook's commit on the branch checked out.
#[cfg(unix)]
pub(crate) const HOOK_COMMITS: &str =
    "git -c user.name=h -c user.email=h@h commit --quiet --allow-empty -m hook";

/// Asserts that adding a worktree of `repository` below `root` left nothing.
#[cfg(unix)]
pub(crate) fn assert_nothing_left(root: &Path, repository: &Path, case: &str) {
    pretty_assertions::assert_eq!(
        (
            std::fs::read_dir(root).unwrap().count(),
            git(repository, &["for-each-ref", "refs/heads/rho"]),
            worktrees(repository),
            locks(repository),
        ),
        (0, String::new(), 1, Vec::new()),
        "{case}"
    );
}

/// How long a test waits for git to come to where it holds it.
#[cfg(unix)]
pub(crate) const TRIPWIRE: std::time::Duration = std::time::Duration::from_secs(20);

/// Holds the git commands that run [`Held::script`] until it opens.
#[cfg(unix)]
pub(crate) struct Held {
    arrived: tokio::net::unix::pipe::Receiver,
    pipes: [PathBuf; 2],
    open: Option<std::fs::File>,
}

#[cfg(unix)]
impl Held {
    pub(crate) fn new(home: &Path) -> Self {
        let pipes = ["arrived", "gate"].map(|name| home.join(name));
        pipes.iter().for_each(|pipe| fifo(pipe));
        let arrived = Self::hold(&pipes[0]);
        Self {
            arrived: tokio::net::unix::pipe::Receiver::from_file(arrived).unwrap(),
            pipes,
            open: None,
        }
    }

    /// Opens `pipe` at both ends, so neither end waits for the other.
    fn hold(pipe: &Path) -> std::fs::File {
        let mut both = std::fs::OpenOptions::new();
        both.read(true).write(true).open(pipe).unwrap()
    }

    /// Says it arrived, then waits until the gate is open, and stays so.
    pub(crate) fn script(&self) -> String {
        let [arrived, gate] = &self.pipes;
        format!("echo > '{}'; : < '{}'", arrived.display(), gate.display())
    }

    /// Waits until `count` arrived.
    pub(crate) async fn arrived(&mut self, count: usize) {
        use tokio::io::AsyncReadExt as _;
        let mut lines = vec![0; count];
        let all = self.arrived.read_exact(&mut lines);
        tokio::time::timeout(TRIPWIRE, all)
            .await
            .expect("fewer git commands run at once")
            .unwrap();
    }

    pub(crate) fn open(&mut self) {
        self.open = Some(Self::hold(&self.pipes[1]));
    }

    /// Holds the git commands of `repository` that write a ref whose name
    /// begins with `prefix`, with the ref's lock taken.
    pub(crate) fn at_ref(&self, repository: &Path, prefix: &str) {
        let script = format!(
            "while read old new name; do case \"$name\" in {prefix}*) ours=yes;; esac; done\n\
             if [ \"$1$ours\" = preparedyes ]; then {}; fi",
            self.script()
        );
        executable(
            &repository.join(".git/hooks/reference-transaction"),
            &script,
        );
    }

    /// Holds each checkout of `repository` amid its files, where the commit
    /// has `*.txt filter=held` in its `.gitattributes`.
    pub(crate) fn at_files(&self, repository: &Path) {
        let smudge = format!("{}; cat", self.script());
        git(repository, &["config", "filter.held.smudge", &smudge]);
    }

    /// Gives `repository` an `origin` that answers once the gate is open.
    pub(crate) fn origin(&self, repository: &Path, home: &Path) {
        let serve = home.join("serve");
        executable(
            &serve,
            &format!("{}; exec git-upload-pack \"$@\"", self.script()),
        );
        let origin = folder_of_repositories(&home.join("remotes"), &["origin"], &[]);
        let origin = origin.join("origin");
        git(repository, &["remote", "add", "origin", path_str(&origin)]);
        git(
            repository,
            &["config", "remote.origin.uploadpack", path_str(&serve)],
        );
    }
}

/// The lock files in `repository`'s Git directory, by their names.
#[cfg(unix)]
pub(crate) fn locks(repository: &Path) -> Vec<String> {
    let mut folders = vec![repository.join(".git")];
    let mut locks = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap();
            if path.is_dir() {
                folders.push(path);
            } else if name.ends_with(".lock") {
                locks.push(name.to_owned());
            }
        }
    }
    locks
}
