//! Finds the newest complete rho release: published, and with the files the
//! install script and the in-place update download on this machine.
//!
//! GitHub's website is asked first, since it does not count against the API's
//! limit of 60 requests an hour per address, which people behind one address
//! share. Its "latest release" page redirects to the release marked Latest,
//! which `release-please.yml` puts on rho's own release only, once its files
//! are uploaded, so while a release is being published it still names the last
//! one. The API's release list is asked only when the website names no
//! complete rho release or does not answer. `scripts/install.sh` and
//! `scripts/install.ps1` look a release up the same way.
//!
//! The website names no prerelease, so where betas count the API names every
//! tag of rho's in one answer, and the website says which has its files. The
//! release list would only name what its first page reaches back to, as each
//! rho release is listed with the ones of the crates released with it.

use std::time::Duration;

use reqwest::{
    header::{HeaderMap, ACCEPT, LOCATION, RETRY_AFTER},
    redirect, Client, Response, StatusCode,
};
use rho_sessions::config::Releases;
use serde::Deserialize;

use crate::version::{is_prerelease, parse_version};

pub const CRATE_NAME: &str = "rho-coding-agent";
const RELEASE_TAG_PREFIX: &str = "rho-coding-agent-v";

/// The archive each release publishes for Windows, as `install.ps1` names it.
pub const WINDOWS_ARCHIVE: &str = "rho-x86_64-pc-windows-msvc.zip";

/// The archive of a release that runs on this machine, as `release-please.yml`
/// uploads it, next to its `.sha256`. `None` where rho publishes none and is
/// built from source.
pub const ARCHIVE: Option<&str> = if cfg!(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
)) {
    Some("rho-x86_64-unknown-linux-gnu.tar.gz")
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("rho-aarch64-apple-darwin.tar.gz")
} else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
    Some(WINDOWS_ARCHIVE)
} else {
    None
};

// GitHub documents 100 as the maximum releases page size. Use it so releases
// for sibling workspace crates cannot hide the latest app release.
const RELEASES_PER_PAGE: usize = 100;

/// How long the website may take in all, and then each request to the API.
//
// Tripwire: the website answered in 0.07 s and the API in 0.66 s from a home
// connection (2026-12-23); 10 s is what the API's request always had.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Why no release could be found, as a sentence for the person who asked:
/// what is wrong, and what to do. rho-ui shows it as it is.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LookupError {
    #[error("Can't reach GitHub ({0}). Check this machine's internet connection, proxy or firewall, then try again")]
    Unreachable(String),
    /// `until` is when GitHub answers again, in Unix seconds, if it said so.
    #[error("GitHub's hourly limit for this network address is used up. Try again {}", when(*.until, &chrono::Local))]
    Limited { until: Option<i64> },
    #[error("GitHub answered {0}. Try again later")]
    Answered(StatusCode),
    #[error("GitHub's answer could not be read ({0}). Try again later")]
    Unreadable(String),
    #[error("GitHub lists no {CRATE_NAME} release with the files this machine needs")]
    NoRelease,
}

impl From<reqwest::Error> for LookupError {
    fn from(error: reqwest::Error) -> Self {
        Self::of(&error, REQUEST_TIMEOUT)
    }
}

/// The tag of the release that a repository's "latest release" page
/// redirects to, as `answer` to a request that follows no redirect names it.
pub fn redirected_tag(answer: &Response) -> Option<&str> {
    let location = answer.headers().get(LOCATION)?.to_str().ok()?;
    location.rsplit('/').next()
}

impl LookupError {
    /// Why a request failed with `error`, where `limit` is the time it had
    /// for what it was doing.
    pub fn of(error: &reqwest::Error, limit: Duration) -> Self {
        if error.is_timeout() {
            return Self::Unreachable(format!("no answer within {} s", limit.as_secs()));
        }
        // The innermost error says what happened, such as a failed DNS
        // lookup; the ones around it only name the request.
        let mut cause: &dyn std::error::Error = error;
        while let Some(source) = cause.source() {
            cause = source;
        }
        let cause = cause.to_string();
        if error.is_decode() {
            Self::Unreadable(cause)
        } else {
            Self::Unreachable(cause)
        }
    }

    /// Why `answer`, whose status says it is none, gives nothing.
    pub fn answered_by(answer: &Response) -> Self {
        Self::answered(
            answer.status(),
            answer.headers(),
            chrono::Utc::now().timestamp(),
        )
    }

    /// Why GitHub's answer of `status` with `headers`, at `now`, is no
    /// release. Only an answer that says it is the limit counts as such: a
    /// company proxy answers 403 too.
    fn answered(status: StatusCode, headers: &HeaderMap, now: i64) -> Self {
        let number = |name: &str| headers.get(name)?.to_str().ok()?.trim().parse::<i64>().ok();
        let used_up = number("x-ratelimit-remaining") == Some(0);
        let refused = matches!(
            status,
            StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
        );
        if !refused || !(used_up || headers.contains_key(RETRY_AFTER)) {
            return Self::Answered(status);
        }
        let until = used_up
            .then(|| number("x-ratelimit-reset"))
            .flatten()
            .or_else(|| number(RETRY_AFTER.as_str()).map(|seconds| now.saturating_add(seconds)));
        Self::Limited { until }
    }
}

/// `until`, in Unix seconds, as a time of day in `zone`, rounded up to the
/// minute, so trying again then is not too early. The offset is named because
/// a client may show it to someone elsewhere.
fn when<Z: chrono::TimeZone>(until: Option<i64>, zone: &Z) -> String
where
    Z::Offset: std::fmt::Display,
{
    until
        .and_then(|until| chrono::DateTime::from_timestamp(until.checked_add(59)?, 0))
        .map_or_else(
            || "in an hour".to_owned(),
            |until| {
                until
                    .with_timezone(zone)
                    .format("after %H:%M (UTC%:z)")
                    .to_string()
            },
        )
}

/// Where rho's releases are.
struct Repository {
    website: String,
    api: String,
    archive: Option<&'static str>,
}

/// The version of the rho release tagged `tag`, if it is one's.
pub fn release_tag_to_version(tag: &str) -> Option<String> {
    let version = tag.strip_prefix(RELEASE_TAG_PREFIX)?.trim();
    parse_version(version)
        .is_some()
        .then(|| version.to_string())
}

/// Whether `tag` is a stable rho release's. GitHub's own marks are not
/// enough: a beta marked Latest by mistake would reach everyone.
fn is_stable(tag: &str) -> bool {
    release_tag_to_version(tag).is_some_and(|version| !is_prerelease(&version))
}

/// The tag of the newest complete stable rho release.
pub async fn latest_release_tag() -> Result<String, LookupError> {
    newest_release_tag(Releases::Stable).await
}

/// The tag of the newest complete rho release among `releases`.
pub async fn newest_release_tag(releases: Releases) -> Result<String, LookupError> {
    Repository {
        website: "https://github.com/matthewyjiang/rho".to_owned(),
        api: "https://api.github.com/repos/matthewyjiang/rho".to_owned(),
        archive: ARCHIVE,
    }
    .newest_tag(releases)
    .await
}

impl Repository {
    async fn newest_tag(&self, releases: Releases) -> Result<String, LookupError> {
        match releases {
            Releases::Stable => self.latest_tag().await,
            Releases::Beta => self.highest_tag().await,
        }
    }

    async fn latest_tag(&self) -> Result<String, LookupError> {
        match tokio::time::timeout(REQUEST_TIMEOUT, self.tag_from_website()).await {
            Ok(Ok(Some(tag))) => return Ok(tag),
            Ok(Ok(None)) => {
                tracing::debug!(target: "rho_coding_agent::update::lookup", "GitHub's website named no complete rho release")
            }
            Ok(Err(error)) => {
                tracing::debug!(target: "rho_coding_agent::update::lookup", %error, "GitHub's website did not answer")
            }
            Err(_) => {
                tracing::debug!(target: "rho_coding_agent::update::lookup", "GitHub's website did not answer in time")
            }
        }
        self.tag_from_api().await
    }

    /// The release marked Latest, if it is a rho release with this machine's
    /// files.
    async fn tag_from_website(&self) -> Result<Option<String>, LookupError> {
        // A redirect is the answer here: to the release, or to the file.
        let client = client(redirect::Policy::none())?;
        let latest = client
            .head(format!("{}/releases/latest", self.website))
            .send()
            .await?;
        let Some(tag) = redirected_tag(&latest).filter(|tag| is_stable(tag)) else {
            return Ok(None);
        };
        Ok(self.has_files(&client, tag).await?.then(|| tag.to_owned()))
    }

    /// Whether the release tagged `tag` has this machine's files, as the
    /// website answers `client`, which follows no redirect. A draft's are
    /// not found, so where rho publishes none to this machine, which builds
    /// it, the files of Windows tell that it is published.
    async fn has_files(&self, client: &Client, tag: &str) -> Result<bool, LookupError> {
        let archive = self.archive.unwrap_or(WINDOWS_ARCHIVE);
        let file = format!("{}/releases/download/{tag}/{archive}", self.website);
        let (archive, checksum) = tokio::try_join!(
            client.head(&file).send(),
            client.head(format!("{file}.sha256")).send(),
        )?;
        // Anything but "not found" says nothing of the file, and would pass
        // off an older release as the newest.
        let found = |file: Response| match file.status() {
            StatusCode::NOT_FOUND => Ok(false),
            status if status.is_redirection() || status.is_success() => Ok(true),
            _ => Err(LookupError::answered_by(&file)),
        };
        Ok(found(archive)? && found(checksum)?)
    }

    /// The tag of the highest version, betas included, that has this
    /// machine's files. Not the one tagged last: a stable release may come
    /// out after a beta of the next version.
    async fn highest_tag(&self) -> Result<String, LookupError> {
        let tags = format!("{}/git/matching-refs/tags/{RELEASE_TAG_PREFIX}", self.api);
        let answer = ask_api(&client(redirect::Policy::default())?, &tags, &[]).await?;
        let mut tags: Vec<_> = answer
            .json::<Vec<TagRef>>()
            .await?
            .into_iter()
            .filter_map(|tag| {
                let tag = tag.name.strip_prefix("refs/tags/")?.to_owned();
                let version = parse_version(&release_tag_to_version(&tag)?)?;
                Some((version, tag))
            })
            .collect();
        tags.sort_unstable();
        let website = client(redirect::Policy::none())?;
        for (_, tag) in tags.into_iter().rev() {
            if self.has_files(&website, &tag).await? {
                return Ok(tag);
            }
        }
        Err(LookupError::NoRelease)
    }

    /// The newest complete stable rho release in the API's list, which lists
    /// the newest first.
    async fn tag_from_api(&self) -> Result<String, LookupError> {
        let client = client(redirect::Policy::default())?;
        let mut page = 1_usize;
        loop {
            let page_query = [("per_page", RELEASES_PER_PAGE), ("page", page)];
            let answer = ask_api(&client, &format!("{}/releases", self.api), &page_query).await?;
            let releases = answer.json::<Vec<Release>>().await?;
            let listed = releases.len();
            let newest = releases.into_iter().find(|release| {
                !release.prerelease
                    && is_stable(&release.tag_name)
                    && release.is_complete(self.archive)
            });
            if let Some(release) = newest {
                return Ok(release.tag_name);
            }
            if listed < RELEASES_PER_PAGE {
                return Err(LookupError::NoRelease);
            }
            page += 1;
        }
    }
}

fn client(redirects: redirect::Policy) -> reqwest::Result<Client> {
    rho_providers::reqwest_client_builder()
        .user_agent(CRATE_NAME)
        .redirect(redirects)
        .timeout(REQUEST_TIMEOUT)
        .build()
}

/// The API's answer to `url` with `query`, unless it refused.
async fn ask_api(
    client: &Client,
    url: &str,
    query: &[(&str, usize)],
) -> Result<Response, LookupError> {
    let answer = client
        .get(url)
        .header(ACCEPT, "application/vnd.github+json")
        .query(query)
        .send()
        .await?;
    if answer.status().is_success() {
        Ok(answer)
    } else {
        Err(LookupError::answered_by(&answer))
    }
}

/// A tag in the API's answer.
#[derive(Deserialize)]
struct TagRef {
    /// `refs/tags/<tag>`.
    #[serde(rename = "ref")]
    name: String,
}

/// A release in the API's list.
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
}

impl Release {
    /// Whether this is published, with `archive` and its checksum.
    fn is_complete(&self, archive: Option<&str>) -> bool {
        let has = |name: &str| self.assets.iter().any(|asset| asset.name == name);
        !self.draft
            && archive.is_none_or(|archive| has(archive) && has(&format!("{archive}.sha256")))
    }
}

#[cfg(test)]
#[path = "release_lookup_tests.rs"]
mod tests;
