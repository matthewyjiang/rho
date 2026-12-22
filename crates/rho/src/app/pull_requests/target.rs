//! Which pull request a text names ([`resolve`]), for the agent's tools and
//! every client request. A host with an adapter has forms of its own: the
//! URLs the forges people connect show, and owners that hold `/`.

use std::path::Path;

use rho_protocol::forge_adapter::{WebUrl, REFERENCE_MAX_CHARS};

#[cfg(doc)]
use super::adapter::ExternalForge;
use super::{
    adapter::run::FailedAs, checkout::origin, inbox::PullRequestError, model::PrId, model::RepoId,
    record::Link, registry::ForgeRegistry,
};
use crate::git::remote::without_user;

/// A pull request a text names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Named {
    pub(crate) pr: PrId,
    /// Where it shows, until a read says: the URL the text gave. Only an
    /// adapter knows its forge's URLs, so for a shorthand on such a host it
    /// is `https://host/owner/name#12`, which names it again.
    pub(crate) url: String,
}

/// The PR `target` names in `workspace`, for a session linked to `links`:
/// one of those by its URL, a URL or `owner/name#N` as it is, and `#N` in
/// the repository of the workspace's `origin`, whatever its checkout. Only a
/// PR on a host `forges` trusts or on the host of the workspace's `origin`
/// is read: a read sends that host the user's sign-in for it, so neither the
/// agent nor a client can pick the host. Git is asked for `origin` only when
/// nothing before settles it.
pub(super) async fn resolve(
    forges: &ForgeRegistry,
    target: &str,
    workspace: &Path,
    links: &[Link],
) -> Result<Named, PullRequestError> {
    let target = target.trim();
    // Clients name a linked PR by its link's URL, whose form only the
    // forge that gave it may know.
    if let Some(link) = links.iter().find(|link| link.url == target) {
        return Ok(Named {
            pr: link.pr.clone(),
            url: link.url.clone(),
        });
    }
    if let Some(named) = claimed(forges, target).await? {
        return Ok(named);
    }
    let invalid = |why: &str| PullRequestError::InvalidTarget(why.to_owned());
    if let Some((host, _)) = split_url(target) {
        if forges.adapter(&host).await.is_some() {
            return adapter_url(target).ok_or_else(|| invalid(ADAPTER_FORMS));
        }
    }
    let gh = |pr: PrId| Named { url: pr.url(), pr };
    let pr = match PrId::parse(target, None) {
        // `owner/name#12` is read as github.com's, unless the workspace is a
        // repository of an adapter's.
        Ok(pr) if target.contains("://") && forges.trusts(&pr.repo.host).await => {
            return Ok(gh(pr))
        }
        Ok(pr) => Some(pr),
        Err(_) => None,
    };
    let origin = origin(forges, workspace).await;
    if let Some(origin) = &origin {
        if !target.contains("://") && forges.adapter(&origin.host).await.is_some() {
            return shorthand(target, origin).ok_or_else(|| invalid(SHORT_FORMS));
        }
    }
    let Some(pr) = pr else {
        return PrId::parse(target, origin.as_ref())
            .map(gh)
            .map_err(invalid);
    };
    let on_origin = origin.is_some_and(|origin| origin.host == pr.repo.host);
    if on_origin || forges.trusts(&pr.repo.host).await {
        return Ok(gh(pr));
    }
    let trusted: Vec<String> = forges
        .trusted()
        .await
        .into_iter()
        .map(|served| served.host)
        .collect();
    Err(PullRequestError::InvalidTarget(format!(
        "rho only reads pull requests on {} or this workspace's origin host, not {}",
        trusted.join(", "),
        pr.repo.host
    )))
}

/// The PR `target` names when an adapter claims it as one of its forge's
/// links or ids ([`ExternalForge::claims`]): its `resolve` says which, and
/// nothing else may. `None` when no adapter claims it.
async fn claimed(forges: &ForgeRegistry, target: &str) -> Result<Option<Named>, PullRequestError> {
    let mut claims = Vec::new();
    for (host, adapter) in forges.adapters().await {
        if adapter.claims(target).await {
            claims.push((host, adapter));
        }
    }
    let (host, adapter) = match claims.len() {
        0 => return Ok(None),
        1 => claims.remove(0),
        _ => {
            let hosts: Vec<&str> = claims.iter().map(|(host, _)| host.as_str()).collect();
            return Err(PullRequestError::InvalidTarget(format!(
                "The forge adapters for {} all claim that reference, so rho can't tell which forge's it is. Change one's link_hosts or reference_pattern in its adapter.",
                hosts.join(" and ")
            )));
        }
    };
    if target.chars().count() > REFERENCE_MAX_CHARS {
        return Err(PullRequestError::InvalidTarget(format!(
            "That reference is longer than {REFERENCE_MAX_CHARS} characters."
        )));
    }
    match adapter.resolve(target).await {
        Ok(Some(pr)) => Ok(Some(Named {
            url: page(target)
                .or_else(|| made_up(&pr.repo, pr.number))
                .ok_or_else(|| PullRequestError::InvalidTarget(SHORT_FORMS.to_owned()))?,
            pr,
        })),
        Ok(None) => Err(PullRequestError::NotFound(format!(
            "The forge adapter for {host} says that is none of its pull requests."
        ))),
        Err(failed) => Err(match failed.kind {
            FailedAs::NotFound => PullRequestError::NotFound(failed.message),
            FailedAs::NoProgram
            | FailedAs::NoVariable
            | FailedAs::NotStarted
            | FailedAs::TimedOut
            | FailedAs::BadAnswer
            | FailedAs::SignedOut
            | FailedAs::Failed => PullRequestError::Read(failed.message),
        }),
    }
}

const ADAPTER_FORMS: &str = "That URL is not a pull request's; rho reads one that ends in \
                             /pull/12, /pulls/12, /merge_requests/12 or /pull-requests/12.";
const SHORT_FORMS: &str = "Give the pull request's URL, owner/name#number, or #number.";

/// The host of a `scheme://` URL, less its user and port, and what follows
/// it, less a query.
fn split_url(url: &str) -> Option<(String, &str)> {
    let (_, rest) = url.split_once("://")?;
    let (authority, path) = rest.split_once('/')?;
    let host = without_user(authority);
    let host = host.split_once(':').map_or(host, |(host, _)| host);
    let path = path.split_once('?').map_or(path, |(path, _)| path);
    Some((host.to_ascii_lowercase(), path))
}

/// The PR a URL on a host with an adapter names, by the word before its
/// number: `/pull/N` (GitHub's), `/pulls/N` (Gitea's), `/-/merge_requests/N`
/// (GitLab's), or `/pull-requests/N` (Bitbucket's), whatever tab of the PR
/// follows; or the `owner/name#N` that [`Named::url`] has.
pub(crate) fn adapter_url(url: &str) -> Option<Named> {
    let (host, path) = split_url(url)?;
    let (path, fragment) = match path.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (path, None),
    };
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let mut words = segments.iter().zip(segments.iter().skip(1)).enumerate();
    // The owner and the name come first, so a repository named `pull` is no
    // such word.
    let found = words.find_map(|(at, (word, number))| {
        let word = matches!(*word, "pull" | "pulls" | "merge_requests" | "pull-requests");
        (at >= 2 && word).then(|| Some((at, number_of(number)?)))?
    });
    let (repo, number) = match found {
        Some((at, number)) => {
            let repo = &segments[..at];
            (repo.strip_suffix(&["-"]).unwrap_or(repo), number)
        }
        None => (&segments[..], number_of(fragment?)?),
    };
    let (name, owner) = repo.split_last().filter(|(_, owner)| !owner.is_empty())?;
    let repo = RepoId {
        host,
        owner: owner.join("/"),
        name: (*name).to_owned(),
    };
    Some(Named {
        url: match found {
            Some(_) => page(url)?,
            None => made_up(&repo, number)?,
        },
        pr: PrId { repo, number },
    })
}

/// `url` without what may hold a secret or name a place in the page: its
/// user, query and fragment.
fn page(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let rest = rest.split(['?', '#']).next()?;
    let (authority, path) = rest.split_once('/')?;
    let host = without_user(authority);
    web(format!("{scheme}://{host}/{path}"))
}

/// `url` if a client may open it: `http` or `https`, on one line.
fn web(url: String) -> Option<String> {
    WebUrl::try_from(url).ok().map(String::from)
}

/// The PR `#N`, `N` or `owner/name#N` names in a workspace whose `origin` is
/// a repository of an adapter's host.
fn shorthand(text: &str, origin: &RepoId) -> Option<Named> {
    let (repo, number) = match text.split_once('#') {
        None => (origin.clone(), text),
        Some(("", number)) => (origin.clone(), number),
        Some((path, number)) => {
            let (owner, name) = path.rsplit_once('/')?;
            if owner.is_empty() || name.is_empty() {
                return None;
            }
            let repo = RepoId {
                host: origin.host.clone(),
                owner: owner.to_owned(),
                name: name.to_owned(),
            };
            (repo, number)
        }
    };
    let number = number_of(number)?;
    Some(Named {
        url: made_up(&repo, number)?,
        pr: PrId { repo, number },
    })
}

fn made_up(repo: &RepoId, number: u32) -> Option<String> {
    let RepoId { host, owner, name } = repo;
    web(format!("https://{host}/{owner}/{name}#{number}"))
}

fn number_of(text: &str) -> Option<u32> {
    text.parse().ok().filter(|&number| number > 0)
}

#[cfg(test)]
#[path = "target_tests.rs"]
mod tests;
