//! Whether the browser keeps sites apart, told from the frames it runs. What
//! rho asks for does not say it: an executable of the user's may drop the
//! switch or not know it.

use crate::cdp::page;
use reqwest::Url;
use std::net::IpAddr;

/// The site of the page whose session is listened to, as far as [`site`] tells.
#[derive(Debug, Default)]
pub(super) struct PageSite(Option<String>);

impl PageSite {
    /// Takes in what a frame of the page's process shows now. Whether that
    /// frame is certain to be from another site than the page.
    pub(super) fn shares_with(&mut self, shown: &page::Frame) -> bool {
        let site = site(&shown.url);
        if shown.parent_id.is_none() {
            self.0 = site;
            return false;
        }
        matches!((&self.0, &site), (Some(page), Some(frame)) if page != frame)
    }

    /// The page may have moved since.
    pub(super) fn lost(&mut self) {
        self.0 = None;
    }
}

/// The last two labels of the host, or an address: what differs between two
/// hosts only if their sites do. Those of one public suffix such as `co.uk`
/// look the same. `None` for what has no host, such as `about:blank`.
fn site(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.trim_end_matches('.');
    if host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok() {
        return Some(host.to_owned());
    }
    let before = host.rmatch_indices('.').nth(1);
    let start = before.map_or(0, |(dot, _)| dot + 1);
    Some(host[start..].to_owned())
}

#[cfg(test)]
#[path = "isolation_tests.rs"]
mod tests;
