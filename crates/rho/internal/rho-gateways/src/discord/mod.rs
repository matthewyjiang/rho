//! Discord: its HTTP API ([`api`]) and the live connection ([`gateway`]),
//! reached only at its own hosts ([`Hosts`]).

pub mod addressed;
pub mod api;
pub mod gateway;
pub mod history;
pub mod ids;
pub mod position;
pub mod post;
pub mod wire;

use std::time::Duration;

use url::Url;

/// The most of one answer or event that is read.
//
// A tripwire, from Discord's own limits: 100 messages with 4,000 characters,
// 6,000 of embeds, 10 attachments, and as much again quoted by a reply, are
// about 10 MB, and a server's event with 500 channels, each with a topic and
// 100 overwrites, about 7 MB.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;

/// The longest a request, or each step of opening a connection, waits for
/// its answer.
//
// The try's requests took under a second. The heartbeat interval Discord
// asks for, 41 to 45 s, is what it takes for silence itself.
const ANSWER_WITHIN: Duration = Duration::from_secs(30);

/// The hosts of the files people attach to messages.
const FILES: [&str; 2] = ["cdn.discordapp.com", "media.discordapp.net"];

/// Whether `url` names a host by `scheme` and nothing about how to sign in
/// or where to knock.
fn is_plain(url: &Url, scheme: &str) -> bool {
    url.scheme() == scheme
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

/// Where the token may go. Nothing a person can set changes it.
#[derive(Clone, Debug)]
pub struct Hosts {
    /// The HTTP API, with no slash at its end.
    api: String,
    /// Stands in for [`FILES`].
    #[cfg(feature = "test-support")]
    fake_files: Option<std::net::SocketAddr>,
}

impl Hosts {
    pub fn discord() -> Self {
        Self {
            api: "https://discord.com/api/v10".to_owned(),
            #[cfg(feature = "test-support")]
            fake_files: None,
        }
    }

    #[cfg(feature = "test-support")]
    pub fn fake(address: std::net::SocketAddr) -> Self {
        Self {
            api: format!("http://{address}/api/v10"),
            fake_files: Some(address),
        }
    }

    /// The address `said`, which a message gave for its file, if it is one of
    /// Discord's own.
    fn file(&self, said: &str) -> Option<Url> {
        let url = Url::parse(said).ok()?;
        if !is_plain(&url, "https") || !FILES.contains(&url.host_str()?) {
            return None;
        }
        #[cfg(feature = "test-support")]
        if let Some(address) = self.fake_files {
            return Url::parse(&format!("http://{address}{}", url.path())).ok();
        }
        Some(url)
    }

    /// The gateway to connect to at the address `said`, which Discord sent,
    /// if it is one of Discord's own; only its host is taken from it. A
    /// WebSocket is asked for over HTTP, so `https` is its scheme.
    fn gateway(&self, said: &str) -> Option<String> {
        const ASKED: &str = "/?v=10&encoding=json";
        let url = Url::parse(said).ok()?;
        let host = url.host_str()?;
        let is_discords = is_plain(&url, "wss") && host.ends_with(".discord.gg");
        is_discords.then(|| format!("https://{host}{ASKED}"))
    }
}

#[cfg(test)]
#[path = "hosts_tests.rs"]
mod tests;
