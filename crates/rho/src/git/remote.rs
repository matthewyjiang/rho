//! Where a git remote's URL points, as rho names a repository: its host
//! and path, never the scheme, port, user or password the URL may carry,
//! which may hold a token. Pull requests (`RepoId`) and Devin's view of the
//! workspace (`published`) read remotes this way.

/// A remote's host and path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Location {
    /// Such as `github.com`, in lowercase.
    pub(crate) host: String,
    /// Such as `owner/name`, less a `.git` suffix and the slashes around.
    pub(crate) path: String,
}

/// Where remote `url` points: `https://host/owner/name`,
/// `ssh://git@host:22/owner/name.git`, or scp's `git@host:owner/name.git`.
/// `None` for a local path, or a URL that names no host.
pub(crate) fn location(url: &str) -> Option<Location> {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    // `scheme://[user@]host[:port]/path`, or scp's `[user@]host:path`.
    let (host, path) = if let Some((_, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/')?;
        let host = without_user(authority);
        (host.split_once(':').map_or(host, |(host, _)| host), path)
    } else {
        let (authority, path) = url.split_once(':')?;
        if authority.contains('/') {
            return None;
        }
        (without_user(authority), path)
    };
    if host.is_empty() {
        return None;
    }
    Some(Location {
        host: host.to_ascii_lowercase(),
        path: path.trim_matches('/').to_owned(),
    })
}

/// `host` from a URL's `[user@]host`.
pub(crate) fn without_user(authority: &str) -> &str {
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
}
