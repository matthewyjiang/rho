//! Whether a checkout's work is published: its tree clean, and every
//! commit of its branch on the upstream the branch tracks, as git last
//! fetched or pushed it, without asking the remote. An agent that works on
//! a machine of its own (Devin Cloud, `devin_runtime::workspace`) sees only
//! what is published.

use std::path::Path;

use rho_protocol::ClientEnvironment;

use super::{host_command, output_within};

/// What a folder's checkout has published.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Checkout {
    /// No git repository holds the folder.
    NotARepository,
    Published(Published),
    Unpublished(Unpublished),
}

/// A clean checkout whose branch's commits are all on its upstream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Published {
    pub(crate) branch: String,
    /// The branch it tracks, as `origin/main`.
    pub(crate) upstream: String,
    /// The commit checked out, in full.
    pub(crate) commit: String,
    /// Where the upstream's remote is, as `github.com/owner/name`, with no
    /// scheme or user.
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
    let git = |args: &[&str]| {
        let mut command = host_command(dir, environment);
        command.args(args);
        command
    };
    // One read for the branch, its upstream, how far apart they are, and
    // every change, untracked files included. With no optional locks, so
    // it never holds `index.lock` against a person's own git.
    let status = output_within(
        &mut git(&[
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=normal",
        ]),
        dir,
    )
    .await
    .map_err(|missing| missing.message(dir))?;
    if !status.status.success() {
        return Err(super::git_failure(&status.stderr, status.status));
    }
    let tracked = match classify(&String::from_utf8_lossy(&status.stdout))? {
        Ok(tracked) => tracked,
        Err(unpublished) => return Ok(Checkout::Unpublished(unpublished)),
    };
    // The URL of the remote the branch tracks, as git would fetch it,
    // without asking it.
    let url = output_within(&mut git(&["ls-remote", "--get-url"]), dir)
        .await
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
    // A local branch's upstream (`.`) or a local path names none, and
    // whoever reads the checkout elsewhere can fetch neither.
    let Tracked {
        branch,
        upstream,
        commit,
    } = tracked;
    Ok(match url.as_deref().and_then(repository) {
        Some(repository) => Checkout::Published(Published {
            branch,
            upstream,
            commit,
            repository,
        }),
        None => Checkout::Unpublished(Unpublished::Unreachable { branch, upstream }),
    })
}

/// A clean checkout whose branch's commits are all on its upstream, as
/// git status says, before its remote is read.
struct Tracked {
    branch: String,
    upstream: String,
    commit: String,
}

/// What `git status --porcelain=v2 --branch` says of a checkout: its
/// branch all on its upstream, or why not; output it cannot read is an
/// error, never taken as published.
fn classify(status: &str) -> Result<Result<Tracked, Unpublished>, String> {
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
    // Git shows no `branch.ab` for an upstream it has no commit of, as one
    // never pushed or since deleted.
    let (Some(upstream), Some(apart)) = (upstream, apart) else {
        return Ok(Err(Unpublished::NoUpstream { branch }));
    };
    // `+<ahead> -<behind>`; behind alone is fine, as the commit is there.
    let (ahead, behind) = apart
        .split_once(' ')
        .and_then(|(ahead, behind)| {
            let ahead = ahead.strip_prefix('+')?.parse::<u64>().ok()?;
            let behind = behind.strip_prefix('-')?.parse::<u64>().ok()?;
            Some((ahead, behind))
        })
        .ok_or_else(unreadable)?;
    if ahead > 0 {
        return Ok(Err(Unpublished::Ahead {
            branch,
            upstream: upstream.to_owned(),
            commits: ahead,
            behind,
        }));
    }
    let commit = commit
        .filter(|commit| commit.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(unreadable)?;
    Ok(Ok(Tracked {
        branch,
        upstream: upstream.to_owned(),
        commit: commit.to_owned(),
    }))
}

/// Where a remote `url` is, as `host/owner/name`; `None` for a local
/// path, or a URL that names no repository on a host.
fn repository(url: &str) -> Option<String> {
    let location = super::remote::location(url)?;
    // A forge names a repository by owner and name at least, as a Windows
    // path (`C:\repo`), which reads as host `c`, does not.
    location
        .path
        .contains('/')
        .then(|| format!("{}/{}", location.host, location.path))
}

#[cfg(test)]
#[path = "published_tests.rs"]
mod tests;
