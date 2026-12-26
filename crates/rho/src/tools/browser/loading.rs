//! What a reply says of a page that was not done when its wait ended.

use super::schema::NAVIGATION_LIMIT;
use super::text;
use crate::browser::{connect, navigation};
use rho_browser::capture::Resource;
use rho_browser::tab::{StillLoading, Unfinished};
use std::collections::BTreeMap;
use std::time::Duration;
use url::Url;

/// How many hosts a reply names. They tell a missing advertisement from the
/// page's own data; more would only cost tokens.
const HOSTS: usize = 2;

/// How many characters of a host a reply shows, its last, which say whose it
/// is. The page chose the rest, up to 253 of them.
const HOST_LIMIT: usize = 60;

/// For an action's or `navigate`'s reply, sentences on what `page` left open.
pub(super) async fn left_open(page: &str, unfinished: &Unfinished) -> String {
    match unfinished {
        Unfinished::Loading(still) => {
            let missing = match missing(still) {
                Some(missing) => format!(": {missing}"),
                None => String::new(),
            };
            format!("{page} is still loading{missing}. Its text may be incomplete; wait and read again if something is missing.")
        }
        Unfinished::LittleText(still) => {
            let missing = missing(still).unwrap_or_else(|| "data".to_owned());
            format!("{page} shows little text and still waits for {missing}. It may fill in or move on; wait and read again if you expected more.")
        }
        Unfinished::WentOn { to } => {
            let to = named(to).await;
            format!("{page} went on to {to}, which had not loaded at the limit of {} s, so it was stopped.", NAVIGATION_LIMIT.as_secs())
        }
        Unfinished::GoesOn { to } => {
            format!("{page} is about to go on to {}.", named(to).await)
        }
        Unfinished::KeepsMoving { pages } => {
            format!("The tab kept moving on by itself, through at least {pages} pages, so the wait for it ended. It may still move on.")
        }
    }
}

/// `to`, which a page chose and the browser's check may not have seen yet, if
/// it may load.
async fn named(to: &str) -> String {
    match tokio::time::timeout(CHECK_LIMIT, navigation::allowed(to)).await {
        Ok(Ok(())) => text::url(to),
        Ok(Err(_)) | Err(_) => "another address".to_owned(),
    }
}

/// For a page whose loading was stopped at the limit, a sentence to add, if it
/// is known what it waited for.
pub(super) fn was_missing(unfinished: Option<Unfinished>) -> String {
    let Some(Unfinished::Loading(still)) = unfinished else {
        return String::new();
    };
    let missing = missing(&still);
    missing.map_or_else(String::new, |missing| format!(" Still missing: {missing}."))
}

/// How long the check of an address may take before a reply leaves it out: as
/// long as a slow name lookup, which the browser's own check waited for too.
const CHECK_LIMIT: Duration = Duration::from_secs(1);

/// Why the page at `from` leading to `to` ended at an error page, given the
/// browser's `reason`.
pub(super) async fn next_failed(from: &str, to: &str, reason: Option<&str>) -> String {
    let why = match reason {
        Some(REFUSED) => format!("was refused: {WHY_REFUSED}"),
        Some(UNCONNECTED) => match unconnected(to).await {
            Some(why) => format!("failed: {why}"),
            None => "failed: the browser could not connect".to_owned(),
        },
        Some(reason) => format!("failed: {reason}"),
        None => "did not load".to_owned(),
    };
    format!(
        "{} went on to {}, which {why}. The tab shows an error page.",
        text::url(from),
        text::url(to)
    )
}

/// What Chrome reports for a page that the browser's check on each load
/// refused; nothing else does.
pub(super) const REFUSED: &str = "net::ERR_BLOCKED_BY_CLIENT";

pub(super) const WHY_REFUSED: &str =
    "it led to a link-local or cloud-metadata address, which the browser does not load";

/// What Chrome reports for a page whose connection rho's proxy did not
/// make, whatever the reason.
pub(super) const UNCONNECTED: &str = "net::ERR_SOCKS_CONNECTION_FAILED";

/// Why the browser could not connect to `url`'s host.
pub(super) async fn unconnected(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    Some(connect::explain(url.host_str()?, url.port_or_known_default()?).await)
}

/// Such as `1 script, 3 images (from cdn.example, ads.example and 2 more
/// hosts)`: what may bring text first.
fn missing(still: &StillLoading) -> Option<String> {
    let mut counts = BTreeMap::new();
    let mut hosts = Vec::new();
    let mut requests: Vec<_> = still.requests.iter().collect();
    // So that the hosts named are those of what may bring text.
    requests.sort_by_key(|request| request.resource);
    for request in requests {
        *counts.entry(request.resource).or_insert(0_usize) += 1;
        if let Some(host) = host(&request.url) {
            if !hosts.contains(&host) {
                hosts.push(host);
            }
        }
    }
    if counts.is_empty() {
        return None;
    }
    let counts: Vec<String> = counts
        .into_iter()
        .map(|(resource, count)| match count {
            1 => format!("1 {}", name(resource)),
            _ => format!("{count} {}s", name(resource)),
        })
        .collect();
    let mut text = counts.join(", ");
    let named = hosts[..hosts.len().min(HOSTS)].join(", ");
    match hosts.len().saturating_sub(HOSTS) {
        _ if hosts.is_empty() => {}
        0 => text.push_str(&format!(" (from {named})")),
        1 => text.push_str(&format!(" (from {named} and 1 more host)")),
        more => text.push_str(&format!(" (from {named} and {more} more hosts)")),
    }
    Some(text)
}

fn name(resource: Resource) -> &'static str {
    match resource {
        Resource::Document => "document",
        Resource::Script => "script",
        Resource::Data => "data request",
        Resource::Stream => "open stream",
        Resource::Stylesheet => "stylesheet",
        Resource::Image => "image",
        Resource::Media => "media file",
        Resource::Font => "font",
        Resource::Other => "other request",
        Resource::Background => "background request",
    }
}

/// The host of `url`, in ASCII, cut at its front. `None` for one with
/// anything but letters, digits, dots and dashes, or an address's colons,
/// which could pass for rho's own words.
fn host(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    let host = url.host_str()?;
    let is_plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':');
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if bare.is_empty() || !bare.chars().all(is_plain) {
        return None;
    }
    Some(match host.len().checked_sub(HOST_LIMIT) {
        None | Some(0) => host.to_owned(),
        Some(over) => format!("…{}", &host[over + 1..]),
    })
}

#[cfg(test)]
#[path = "loading_tests.rs"]
mod tests;
