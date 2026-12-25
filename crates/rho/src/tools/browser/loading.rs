//! What a reply says of a page that was still loading when its wait ended.

use rho_browser::capture::Resource;
use rho_browser::tab::StillLoading;
use std::collections::BTreeMap;
use url::Url;

/// How many hosts a reply names. They tell a missing advertisement from the
/// page's own data; more would only cost tokens.
const HOSTS: usize = 2;

/// How many characters of a host a reply shows, its last, which say whose it
/// is. The page chose the rest, up to 253 of them.
const HOST_LIMIT: usize = 60;

/// For an action's or `navigate`'s reply: `page` can be read, but `still`
/// waits for something.
pub(super) fn is_loading(page: &str, still: &StillLoading) -> String {
    let missing = match missing(still) {
        Some(missing) => format!(": {missing}"),
        None => String::new(),
    };
    format!("{page} is still loading{missing}. Its text may be incomplete; wait and read again if something is missing.")
}

/// For a page whose loading was stopped at the limit, a sentence to add, if it
/// is known what it waited for.
pub(super) fn was_missing(still: Option<StillLoading>) -> String {
    still
        .and_then(|still| missing(&still))
        .map_or_else(String::new, |missing| format!(" Still missing: {missing}."))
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
