//! Which pull request a text names ([`resolve`]), for the agent's tools and
//! every client request. A host with an adapter has forms of its own: the
//! URLs the forges people connect show, and owners that hold `/`.

use std::path::Path;

use futures_util::future::join_all;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use rho_protocol::forge_adapter::WebUrl;

#[cfg(doc)]
use super::adapter::ExternalForge;
use super::{
    adapter::{run::FailedAs, too_long, web_host, Claim},
    checkout::origin,
    inbox::PullRequestError,
    model::PrId,
    model::RepoId,
    record::Link,
    registry::ForgeRegistry,
};
use crate::git::remote::without_user;

/// A pull request a text names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Named {
    pub(crate) pr: PrId,
    /// Where it shows, until a read says: the URL the text gave. Only an
    /// adapter knows its forge's URLs, so for a shorthand on such a host it
    /// is one rho makes up ([`made_up`]).
    pub(crate) url: String,
}

/// The PR `target` names in `workspace`, given the session's `links` and
/// each other session's that `target` [`names_as_made_up`]: one of those by
/// its URL, what an adapter claims as its `resolve` reads it, a URL or
/// `owner/name#N` as it is, and `#N` in the repository of the workspace's
/// `origin`, whatever its checkout. Only a PR on a host `forges` trusts or
/// on the host of the workspace's `origin` is read: a read sends that host
/// the user's sign-in for it, so neither the agent nor a client can pick the
/// host. Git is asked for `origin` only when nothing before settles it.
pub(super) async fn resolve(
    forges: &ForgeRegistry,
    target: &str,
    workspace: &Path,
    links: &[Link],
) -> Result<Named, PullRequestError> {
    let target = target.trim();
    // Clients name a linked PR by its link's URL, whose form only the
    // forge that gave it may know, or by the one rho made up for it before
    // a read gave that.
    let names = |link: &&Link| link.url == target || names_as_made_up(target, &link.pr);
    if let Some(link) = links.iter().find(names) {
        return Ok(Named {
            pr: link.pr.clone(),
            url: link.url.clone(),
        });
    }
    match claimed(forges, target).await? {
        Claimed::By(named) => Ok(named),
        Claimed::ByNone => by_form(forges, target, workspace).await,
        Claimed::Unsaid(why) => match web_host(target) {
            // rho's own forms may read it as another repository's, which a
            // link would then keep.
            Some(host) if forges.adapter(&host).await.is_some() => Err(PullRequestError::Read(why)),
            // It names its host, so they can't read it as another forge's.
            Some(_) => {
                let named = by_form(forges, target, workspace).await;
                named.map_err(|error| PullRequestError::InvalidTarget(format!("{error} {why}")))
            }
            None => Err(PullRequestError::Read(format!(
                "{why} Give the pull request's URL instead."
            ))),
        },
    }
}

/// The PR `target`, which no adapter claims, names in one of rho's own
/// forms.
async fn by_form(
    forges: &ForgeRegistry,
    target: &str,
    workspace: &Path,
) -> Result<Named, PullRequestError> {
    let invalid = |why: &str| PullRequestError::InvalidTarget(why.to_owned());
    if let Some((host, _)) = split_url(target) {
        if let Some(forge) = forges.trusted_host(&host).await {
            let named = forge.reference(target, None).map_err(invalid)?;
            if named.pr.repo.host != host {
                return Err(invalid("The pull request URL names a different host."));
            }
            return Ok(named);
        }
    }
    // An unconfigured Enterprise host may still serve its own origin. Without
    // an origin, qualified shorthand defaults to github.com.
    let origin = origin(forges, workspace).await.unwrap_or_default();
    if let Some(origin) = origin.as_ref().filter(|_| !target.contains("://")) {
        if let Some(forge) = forges.trusted_host(&origin.host).await {
            return forge.reference(target, Some(origin)).map_err(invalid);
        }
    }
    let pr = PrId::parse(target, None)
        .or_else(|_| PrId::parse(target, origin.as_ref()))
        .map_err(invalid)?;
    let on_origin = origin.is_some_and(|origin| origin.host == pr.repo.host);
    if on_origin || forges.trusts(&pr.repo.host).await {
        return Ok(Named { url: pr.url(), pr });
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

/// What the adapters say of a text.
enum Claimed {
    /// One claims it, and its `resolve` says which PR it names.
    By(Named),
    ByNone,
    /// None that says claims it, and one that may didn't say: which and why,
    /// for people.
    Unsaid(String),
}

/// Asks the adapters, all at once, whether `target` is one of their forge's
/// links or ids ([`ExternalForge::claims`]), and the `resolve` of the one
/// that claims it, which alone may say what it names. A URL on a trusted
/// host is that host's own: no other adapter may claim it, so none is asked.
async fn claimed(forges: &ForgeRegistry, target: &str) -> Result<Claimed, PullRequestError> {
    let adapters = match web_host(target) {
        Some(host) if forges.trusts(&host).await => {
            let own = forges.adapter(&host).await;
            own.map(|adapter| (host, adapter)).into_iter().collect()
        }
        Some(_) | None => forges.adapters().await,
    };
    let asked = adapters.iter().map(|(_, adapter)| adapter.claims(target));
    let said = join_all(asked).await;
    let mut claims = Vec::new();
    let mut unsaid = None;
    for ((host, adapter), claim) in adapters.into_iter().zip(said) {
        match claim {
            Claim::Yes => claims.push((host, adapter)),
            Claim::No => {}
            Claim::Unsaid(failed) => {
                unsaid.get_or_insert_with(|| {
                    format!(
                        "The forge adapter for {host} may know it, but doesn't say what it can do: {}",
                        failed.message
                    )
                });
            }
        }
    }
    let (host, adapter) = match claims.len() {
        0 => return Ok(unsaid.map_or(Claimed::ByNone, Claimed::Unsaid)),
        1 => claims.remove(0),
        _ => {
            let hosts: Vec<&str> = claims.iter().map(|(host, _)| host.as_str()).collect();
            return Err(PullRequestError::InvalidTarget(format!(
                "The forge adapters for {} all claim that reference, so rho can't tell which forge's it is. Change one's link_hosts or reference_pattern in its adapter.",
                hosts.join(" and ")
            )));
        }
    };
    if let Some(why) = too_long(target) {
        return Err(PullRequestError::InvalidTarget(why));
    }
    match adapter.resolve(target).await {
        Ok(Some(pr)) => {
            // A query or fragment may be all that tells its link from
            // another's, and `page` cuts it.
            let whole = Some(target).filter(|target| !target.contains(['?', '#']));
            let url = whole
                .and_then(page)
                .or_else(|| made_up(&pr))
                .ok_or_else(|| PullRequestError::InvalidTarget(SHORT_FORMS.to_owned()))?;
            Ok(Claimed::By(Named { pr, url }))
        }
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

pub(super) fn adapter_reference(
    text: &str,
    origin: Option<&RepoId>,
) -> Result<Named, &'static str> {
    match origin {
        Some(repo) => shorthand(text, repo).ok_or(SHORT_FORMS),
        None => adapter_url(text).ok_or(ADAPTER_FORMS),
    }
}

const ADAPTER_FORMS: &str = "That URL is not a pull request's; rho reads one that ends in \
                             /pull/12, /pulls/12, /merge_requests/12 or /pull-requests/12.";
const SHORT_FORMS: &str = "Give the pull request's URL, owner/name#number, or #number.";

/// The host of a `scheme://` URL, less its user and port, and what follows
/// it, less a query.
pub(super) fn split_url(url: &str) -> Option<(String, &str)> {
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
/// follows. Not one rho made up: only a link tells that from the URL of a
/// file's line ([`names_as_made_up`]).
pub(crate) fn adapter_url(url: &str) -> Option<Named> {
    let (host, path) = split_url(url)?;
    let path = path.split_once('#').map_or(path, |(path, _)| path);
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let mut words = segments.iter().zip(segments.iter().skip(1)).enumerate();
    // The owner and the name come first, so a repository named `pull` is no
    // such word.
    let (at, number) = words.find_map(|(at, (word, number))| {
        let word = matches!(*word, "pull" | "pulls" | "merge_requests" | "pull-requests");
        (at >= 2 && word).then(|| Some((at, number_of(number)?)))?
    })?;
    let repo = &segments[..at];
    let repo = repo.strip_suffix(&["-"]).unwrap_or(repo);
    let (name, owner) = repo.split_last().filter(|(_, owner)| !owner.is_empty())?;
    let repo = RepoId {
        host,
        owner: owner.join("/"),
        name: (*name).to_owned(),
    };
    Some(Named {
        url: page(url)?,
        pr: PrId { repo, number },
    })
}

/// `url` without what may hold a secret or name a place in the page: its
/// user, query and fragment.
pub(super) fn page(url: &str) -> Option<String> {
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
    // Prose.
    if text.contains(char::is_whitespace) {
        return None;
    }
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
    // `origin`'s too: they reach prompts.
    if [&repo.owner, &repo.name]
        .iter()
        .any(|part| part.contains(char::is_control))
    {
        return None;
    }
    let number = number_of(number)?;
    let pr = PrId { repo, number };
    Some(Named {
        url: made_up(&pr)?,
        pr,
    })
}

/// What [`made_up`] keeps of an owner's and a name's characters: those no
/// URL gives a meaning.
const KEPT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// The URL of `pr` until a read gives its forge's, when the text that named
/// it is none: `https://host/owner/name#12`, with the owner and name
/// encoded, `%` too, so that no two pull requests share one. rho never reads
/// such a URL, which may be another page's, but compares it with those of
/// the links it has ([`names_as_made_up`]).
fn made_up(pr: &PrId) -> Option<String> {
    let RepoId { host, owner, name } = &pr.repo;
    let path: Vec<String> = owner
        .split('/')
        .chain([name.as_str()])
        .map(|part| utf8_percent_encode(part, KEPT).to_string())
        .collect();
    web(format!("https://{host}/{}#{}", path.join("/"), pr.number))
}

/// Whether `target` is the URL rho makes up for `pr`.
pub(super) fn names_as_made_up(target: &str, pr: &PrId) -> bool {
    made_up(pr).as_deref() == Some(target.trim())
}

pub(super) fn number_of(text: &str) -> Option<u32> {
    text.parse().ok().filter(|&number| number > 0)
}

#[cfg(test)]
#[path = "target_tests.rs"]
mod tests;
