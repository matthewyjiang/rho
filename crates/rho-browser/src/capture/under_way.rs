//! The requests of a tab that have not ended.

use super::requests::{Gap, Request, RequestId, Requests};

/// What a request is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Resource {
    /// The page itself, or a frame's.
    Document,
    Script,
    /// What a script asked for.
    Data,
    /// An event stream or a WebSocket, which may stay open for good.
    Stream,
    Stylesheet,
    Image,
    /// Video, audio or their subtitles.
    Media,
    Font,
    /// Such as a beacon or the page's icon.
    Other,
}

impl Resource {
    /// `kind` is the browser's name for it, as in [`Request::kind`].
    fn of(kind: &str) -> Self {
        match kind {
            "Document" => Self::Document,
            "Script" => Self::Script,
            "EventSource" | "WebSocket" => Self::Stream,
            "Stylesheet" => Self::Stylesheet,
            "Image" => Self::Image,
            "Media" | "TextTrack" => Self::Media,
            "Font" => Self::Font,
            "Ping" | "CSPViolationReport" | "Prefetch" | "Preflight" | "Manifest" | "Other" => {
                Self::Other
            }
            // `XHR`, `Fetch`, and any kind rho does not know, so that a page
            // waiting for one does not pass for complete.
            _ => Self::Data,
        }
    }

    /// Whether what comes back may put text on the page.
    pub(crate) fn brings_text(self) -> bool {
        match self {
            Self::Document | Self::Script | Self::Data | Self::Stream => true,
            Self::Stylesheet | Self::Image | Self::Media | Self::Font | Self::Other => false,
        }
    }
}

/// A request that has not ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub resource: Resource,
    /// As the page gave it, cut if long.
    pub url: String,
}

/// What a tab's page, its frames and workers wait for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnderWay {
    pub(crate) open: Vec<OpenRequest>,
    /// The latest request that may bring text, ended or not.
    pub(crate) newest_text: Option<RequestId>,
    /// Whether an open request was dropped to make room, so that `open` may
    /// miss some.
    pub(crate) misses_some: bool,
}

impl UnderWay {
    /// `document` is the number of the one the tab shows.
    pub(super) fn of(requests: &Requests, document: u64) -> Self {
        let brings_text = |request: &&Request| Resource::of(&request.kind).brings_text();
        Self {
            open: requests
                .iter()
                .filter(|request| request.is_under_way())
                .map(|request| OpenRequest {
                    resource: Resource::of(&request.kind),
                    url: request.url.clone(),
                })
                .collect(),
            newest_text: requests.iter().filter(brings_text).map(|it| it.id).last(),
            misses_some: requests.dropped_open_of(document),
        }
    }
}

impl Request {
    /// Whether it has not ended, as far as was seen.
    pub(super) fn is_under_way(&self) -> bool {
        !self.has_ended && self.gap != Some(Gap::PageLeft)
    }
}

#[cfg(test)]
#[path = "under_way_tests.rs"]
mod tests;
