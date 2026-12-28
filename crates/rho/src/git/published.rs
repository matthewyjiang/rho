//! Whether a checkout's work is published: its tree clean, and the commit
//! it has checked out on a remote another machine can fetch, as git last
//! fetched or pushed it, without asking the remote. An agent that works on
//! a machine of its own (Devin Cloud, `devin_runtime::workspace`) sees only
//! what is published.

use std::path::Path;

use rho_protocol::ClientEnvironment;
use tokio::process::Command;

use super::{output_within, Reader};

/// What a folder's checkout has published.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Checkout {
    /// No git repository holds the folder.
    NotARepository,
    Published(Published),
    Unpublished(Unpublished),
}

/// A clean checkout on a branch whose commit a remote has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Published {
    pub(crate) branch: String,
    /// The branch of `repository` that has the commit, as the remote names
    /// it (`main`, not `origin/main`): the one `branch` tracks when that
    /// has it, as after a push, else any, as for a branch just made from
    /// it.
    pub(crate) remote_branch: String,
    /// The commit checked out, in full.
    pub(crate) commit: String,
    /// Where that remote branch's repository is, as `github.com/owner/name`,
    /// with no scheme, user or password.
    pub(crate) repository: String,
}

/// Why a checkout's work is not all published.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unpublished {
    /// No branch is checked out.
    Detached,
    /// Changes nobody committed, untracked files included.
    Changes { branch: String },
    /// The branch tracks a local branch, or a remote that names no
    /// repository on a host, such as a local path.
    Unreachable { branch: String, upstream: String },
    /// The branch tracks no upstream, or one git has no commit of.
    NoUpstream { branch: String },
    /// The branch has `commits` its upstream lacks, and lacks `behind` of
    /// the upstream's.
    Ahead {
        branch: String,
        upstream: String,
        commits: u64,
        behind: u64,
    },
}

/// What the checkout holding `dir` has published, read by git as
/// `environment` runs it; why git could not say, for people.
pub(crate) async fn read(dir: &Path, environment: &ClientEnvironment) -> Result<Checkout, String> {
    // Read from the folders, so a failing git is never taken for no
    // repository.
    if !dir
        .ancestors()
        .any(|folder| super::git_dir_at(folder).is_some())
    {
        return Ok(Checkout::NotARepository);
    }
    let git = Git { dir, environment };
    let reader = Reader::of_client(dir, environment);
    // One read for the branch, its upstream, how far apart they are, and
    // every change, untracked files included.
    let mut status = reader.contents().await?.status(reader);
    status.args(["--porcelain=v2", "--branch", "--untracked-files=normal"]);
    let status = git.run(status).await?;
    let clean = match classify(&status)? {
        Ok(clean) => clean,
        Err(unpublished) => return Ok(Checkout::Unpublished(unpublished)),
    };
    let Clean {
        branch,
        commit,
        upstream,
    } = clean;
    let published = |remote_branch: String, repository: String| {
        Ok(Checkout::Published(Published {
            branch: branch.clone(),
            remote_branch,
            commit: commit.clone(),
            repository,
        }))
    };
    // Why not, should no remote branch have the commit.
    let refusal = match upstream {
        None => Unpublished::NoUpstream {
            branch: branch.clone(),
        },
        Some(upstream) => {
            // The URL of the remote the branch tracks, as git would fetch
            // it; `.` for a local branch, which names no repository.
            let url = git.output(&["ls-remote", "--get-url"]).await?;
            match repository(&url) {
                None => Unpublished::Unreachable {
                    branch: branch.clone(),
                    upstream: upstream.name,
                },
                // Behind alone is fine, as the commit is there.
                Some(repository) if upstream.ahead == 0 => {
                    let merge = git
                        .output(&["config", &format!("branch.{branch}.merge")])
                        .await?;
                    let on_remote = merge.strip_prefix("refs/heads/").unwrap_or(&merge);
                    return published(on_remote.to_owned(), repository);
                }
                Some(_) => Unpublished::Ahead {
                    branch: branch.clone(),
                    upstream: upstream.name,
                    commits: upstream.ahead,
                    behind: upstream.behind,
                },
            }
        }
    };
    // A branch tracking nothing, or what lacks its commit, may still be on
    // a remote's branch, as a branch just made from it is.
    match on_remote(&git, &commit).await? {
        Some((remote_branch, repository)) => published(remote_branch, repository),
        None => Ok(Checkout::Unpublished(refusal)),
    }
}

/// The first remote branch that has `commit`, as its remote names it
/// (`main`), with where its repository is, among the remotes that name one
/// on a host.
async fn on_remote(git: &Git<'_>, commit: &str) -> Result<Option<(String, String)>, String> {
    let having = git
        .output(&[
            "for-each-ref",
            "--contains",
            commit,
            "--format=%(refname:lstrip=2)",
            "refs/remotes",
        ])
        .await?;
    let having: Vec<&str> = having
        .lines()
        .filter(|name| !name.ends_with("/HEAD"))
        .collect();
    if having.is_empty() {
        return Ok(None);
    }
    // Each remote's URL read once, however many of its branches have it.
    let mut remotes = Vec::new();
    for remote in git.output(&["remote"]).await?.lines() {
        let url = git.output(&["ls-remote", "--get-url", remote]).await?;
        remotes.push((remote.to_owned(), repository(&url)));
    }
    Ok(having.into_iter().find_map(|remote_branch| {
        // The longest remote name it starts with, as a remote's name may
        // hold a `/`.
        let (name, repository) = remotes
            .iter()
            .filter_map(|(remote, repository)| {
                let name = remote_branch
                    .strip_prefix(remote.as_str())?
                    .strip_prefix('/')?;
                Some((remote.len(), name, repository))
            })
            .max_by_key(|(length, ..)| *length)
            .map(|(_, name, repository)| (name, repository))?;
        Some((name.to_owned(), repository.clone()?))
    }))
}

/// git in the checkout, as its caller's environment runs it.
struct Git<'a> {
    dir: &'a Path,
    environment: &'a ClientEnvironment,
}

impl Git<'_> {
    /// What `git args` printed, trimmed, run within the git deadline; why
    /// it did not run or failed, for people.
    async fn output(&self, args: &[&str]) -> Result<String, String> {
        self.run(Reader::of_client(self.dir, self.environment).names(args))
            .await
    }

    /// [`Self::output`] of `command`, git in this checkout.
    async fn run(&self, mut command: Command) -> Result<String, String> {
        let output = output_within(&mut command, self.dir)
            .await
            .map_err(|missing| missing.message(self.dir))?;
        if !output.status.success() {
            return Err(super::git_failure(&output.stderr, output.status));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }
}

/// A clean checkout's branch, its commit, and the upstream it tracks, if
/// git has a commit of one, as git status says.
struct Clean {
    branch: String,
    commit: String,
    upstream: Option<Upstream>,
}

/// The branch a checkout's branch tracks, and how far apart they are.
struct Upstream {
    /// Such as `origin/main`, or `main` for a local branch.
    name: String,
    /// Commits the branch has that it lacks.
    ahead: u64,
    /// Commits it has that the branch lacks.
    behind: u64,
}

/// What `git status --porcelain=v2 --branch` says of a checkout: clean on
/// a branch, or why not; output it cannot read is an error, never taken as
/// published.
fn classify(status: &str) -> Result<Result<Clean, Unpublished>, String> {
    let mut commit = None;
    let mut branch = None;
    let mut upstream = None;
    let mut apart = None;
    let mut changed = false;
    for line in status.lines() {
        match line.strip_prefix("# ") {
            Some(header) => match header.split_once(' ') {
                Some(("branch.oid", oid)) => commit = Some(oid),
                Some(("branch.head", head)) => branch = Some(head),
                Some(("branch.upstream", name)) => upstream = Some(name),
                Some(("branch.ab", ab)) => apart = Some(ab),
                _ => {}
            },
            None => changed |= !line.is_empty(),
        }
    }
    let unreadable = || format!("git status said what rho can't read:\n{status}");
    let branch = match branch {
        None => return Err(unreadable()),
        Some("(detached)") => return Ok(Err(Unpublished::Detached)),
        Some(branch) => branch.to_owned(),
    };
    if changed {
        return Ok(Err(Unpublished::Changes { branch }));
    }
    // A branch with no commit yet (`(initial)`) has none to publish.
    let Some(commit) = commit
        .filter(|commit| !commit.is_empty() && commit.bytes().all(|byte| byte.is_ascii_hexdigit()))
    else {
        return match commit {
            Some("(initial)") => Ok(Err(Unpublished::NoUpstream { branch })),
            _ => Err(unreadable()),
        };
    };
    // Git shows no `branch.ab` for an upstream it has no commit of, as one
    // never pushed or since deleted.
    let upstream = match (upstream, apart) {
        (Some(name), Some(apart)) => {
            // `+<ahead> -<behind>`.
            let (ahead, behind) = apart
                .split_once(' ')
                .and_then(|(ahead, behind)| {
                    let ahead = ahead.strip_prefix('+')?.parse::<u64>().ok()?;
                    let behind = behind.strip_prefix('-')?.parse::<u64>().ok()?;
                    Some((ahead, behind))
                })
                .ok_or_else(unreadable)?;
            Some(Upstream {
                name: name.to_owned(),
                ahead,
                behind,
            })
        }
        _ => None,
    };
    Ok(Ok(Clean {
        branch,
        commit: commit.to_owned(),
        upstream,
    }))
}

/// Where a remote `url` is, as `host/owner/name`; `None` for a local
/// path, a local branch's `.`, or a URL that names no repository on a
/// host.
fn repository(url: &str) -> Option<String> {
    let location = super::remote::location(url)?;
    // Devin Cloud reaches repositories through its forges' integrations
    // (GitHub, GitLab, Bitbucket, Azure DevOps), which name one by owner
    // and name at least.
    location
        .path
        .contains('/')
        .then(|| format!("{}/{}", location.host, location.path))
}

#[cfg(test)]
#[path = "published_tests.rs"]
mod tests;
