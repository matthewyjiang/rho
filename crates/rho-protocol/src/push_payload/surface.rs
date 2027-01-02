//! What a push about a session's surfaces carries: that something on them
//! waits for the person, which no request of the session asks.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::SURFACES_VERSION;

/// Something on a session's surfaces that waits: the session, which tapping
/// opens, and what to show. It names no request, so nothing can be answered
/// from the lock screen. `Debug` leaves the text out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SurfacePush {
    v: u32,
    pub session: crate::SessionId,
    /// The session's title, cut to fit ([`super::PushContent::fit`]).
    pub title: String,
    /// What waits, cut to fit: the title of the part of the surface.
    pub question: String,
}

impl SurfacePush {
    /// The content for `session`, titled `title`, where `question` waits.
    pub fn new(
        session: crate::SessionId,
        title: impl Into<String>,
        question: impl Into<String>,
    ) -> Self {
        Self {
            v: SURFACES_VERSION,
            session,
            title: title.into(),
            question: question.into(),
        }
    }
}

impl fmt::Debug for SurfacePush {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SurfacePush")
            .field("session", &self.session)
            .field("title", &"..")
            .field("question", &"..")
            .finish()
    }
}
