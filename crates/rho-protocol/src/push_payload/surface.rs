//! What a push about a session's surfaces carries: that something on them
//! waits for the person, which no request of the session asks.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::{fitted, CutToFit, Field};

/// The version of [`SurfacePushContent`] this crate writes and reads. A
/// device that reads only [`super::PUSH_CONTENT_VERSION`] shows the
/// notification's clear text alone.
pub const SURFACE_PUSH_CONTENT_VERSION: u32 = 2;

/// What a sealed push about a session's surfaces holds: the session, which
/// tapping opens, and what to show. It names no request, so nothing can be
/// answered from the lock screen. Sealed as a [`super::PushContent`] is,
/// and told from one by its `v`. Protocol minors may add optional fields,
/// which an older device ignores. `Debug` leaves the text out.
///
/// # Next major
///
/// NEXT_MAJOR(rho-protocol): make a push's content one enum over its version, with PushContent and SurfacePushContent as variants, and seal and open it with one pair of functions.
///
/// `PushContent` requires a request and a fingerprint, which a minor cannot
/// make optional; until then a reader looks at `v` first.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SurfacePushContent {
    /// [`SURFACE_PUSH_CONTENT_VERSION`].
    pub v: u32,
    pub session: crate::SessionId,
    /// The session's title, cut to fit ([`Self::fit`]).
    pub title: String,
    /// What waits, cut to fit: the title of the part of the surface.
    pub question: String,
}

impl SurfacePushContent {
    /// The content for `session`, titled `title`, where `question` waits.
    pub fn new(
        session: crate::SessionId,
        title: impl Into<String>,
        question: impl Into<String>,
    ) -> Self {
        Self {
            v: SURFACE_PUSH_CONTENT_VERSION,
            session,
            title: title.into(),
            question: question.into(),
        }
    }

    /// The content with its text cut so its JSON is at most `max_bytes`, as
    /// [`super::PushContent::fit`] cuts it. `None` when even that does not
    /// fit.
    pub fn fit(self, max_bytes: usize) -> Option<Self> {
        fitted(self, max_bytes)
    }
}

impl CutToFit for SurfacePushContent {
    fn text(&mut self, field: Field) -> &mut String {
        match field {
            Field::Question => &mut self.question,
            Field::Title => &mut self.title,
        }
    }
}

impl fmt::Debug for SurfacePushContent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SurfacePushContent")
            .field("v", &self.v)
            .field("session", &self.session)
            .field("title", &"..")
            .field("question", &"..")
            .finish()
    }
}
