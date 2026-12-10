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
    /// scheme or user; `None` when git names no remote URL rho can read.
    pub(crate) repository: Option<String>,
}

/// Why a checkout's work is not all published.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unpublished {
    /// No branch is checked out.
    Detached,
    /// Changes nobody committed, untracked files included.
    Changes { branch: String },
    /// The branch tracks no upstream, or one git has no commit of.
    NoUpstream { branch: String },
    /// The branch has `commits` its upstream lacks.
    Ahead {
        branch: String,
        upstream: String,
        commits: u64,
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
    // every change, untracked files included.
    let status = output_within(
        &mut git(&[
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
    let published = match classify(&String::from_utf8_lossy(&status.stdout)) {
        Ok(published) => published,
        Err(unpublished) => return Ok(Checkout::Unpublished(unpublished)),
    };
    // The URL of the remote the branch tracks, as git would fetch it,
    // without asking it.
    let url = output_within(&mut git(&["ls-remote", "--get-url"]), dir)
        .await
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
    Ok(Checkout::Published(Published {
        repository: url.as_deref().and_then(repository),
        ..published
    }))
}

/// What `git status --porcelain=v2 --branch` says of a checkout: its
/// branch published, with no repository yet, or why not.
fn classify(status: &str) -> Result<Published, Unpublished> {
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
    let branch = match branch {
        Some(branch) if branch != "(detached)" => branch.to_owned(),
        _ => return Err(Unpublished::Detached),
    };
    if changed {
        return Err(Unpublished::Changes { branch });
    }
    // Git shows no `branch.ab` for an upstream it has no commit of, as one
    // never pushed or since deleted.
    let (Some(upstream), Some(apart)) = (upstream, apart) else {
        return Err(Unpublished::NoUpstream { branch });
    };
    let ahead = apart
        .split_whitespace()
        .find_map(|count| count.strip_prefix('+'))
        .and_then(|count| count.parse::<u64>().ok())
        .unwrap_or(0);
    if ahead > 0 {
        return Err(Unpublished::Ahead {
            branch,
            upstream: upstream.to_owned(),
            commits: ahead,
        });
    }
    Ok(Published {
        branch,
        upstream: upstream.to_owned(),
        commit: commit.unwrap_or_default().to_owned(),
        repository: None,
    })
}

/// Where a remote `url` is, as `host/path` less a `.git` suffix: never
/// its scheme, port, user or password, which may hold a token. `None` for
/// a local path, or a URL that names no host.
fn repository(url: &str) -> Option<String> {
    let (host, path) = match url::Url::parse(url) {
        Ok(parsed) if parsed.scheme() == "file" => return None,
        Ok(parsed) => (parsed.host_str()?.to_owned(), parsed.path().to_owned()),
        // scp's `[user@]host:path`, which has no password.
        Err(_) if !url.contains("://") => {
            let (authority, path) = url.split_once(':')?;
            let host = authority.rsplit('@').next()?;
            if host.is_empty() || host.contains('/') {
                return None;
            }
            (host.to_owned(), path.to_owned())
        }
        Err(_) => return None,
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    Some(format!("{host}/{path}"))
}

#[cfg(test)]
#[path = "published_tests.rs"]
mod tests;
