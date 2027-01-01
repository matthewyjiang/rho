//! The unloaded prefix belongs to the attachment, not its live stream cursor.
//! Replacing it on reset also drops any request against the previous document.
use std::{future::Future, pin::Pin};

use super::{
    DaemonEvents, DaemonLaunch, DaemonSession, DaemonView, Following, SessionAttachParams,
    SessionAttachQuery,
};
use crate::tui::{daemon_failure::ask_on, TerminalScreen};
use rho_protocol::{
    methods::SessionHistory, EntryId, ErrorCode, JobState, Replay, ReplayWindow,
    SessionHistoryParams, SessionHistoryResponse,
};

// The window Rho UI uses: #2242 measured whole resets taking minutes on
// slow links, versus about five seconds for this window even at p99.
const PAGE_BYTES: u64 = 64 * 1024;

impl DaemonLaunch {
    pub(super) fn attach_query(&self, params: SessionAttachParams) -> SessionAttachQuery {
        let query = SessionAttachQuery::new(params);
        match self.screen {
            TerminalScreen::Alternate => query.with_window(ReplayWindow::new(PAGE_BYTES)),
            // Native scrollback cannot prepend rows or tell us when to fetch them.
            TerminalScreen::Main => query,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum Load {
    Scroll,
    Search,
    Start,
    Copy,
}

type Page = Pin<Box<dyn Future<Output = Result<SessionHistoryResponse, String>> + Send>>;
#[derive(Default)]
pub(super) struct History {
    earlier: Option<EntryId>,
    page: Option<Page>,
    intent: Option<Load>,
    failed: bool,
}

impl History {
    pub(super) fn new(earlier: Option<EntryId>) -> Self {
        Self {
            earlier,
            ..Self::default()
        }
    }

    pub(super) async fn next(&mut self) -> DaemonView {
        let Some(page) = &mut self.page else {
            return std::future::pending().await;
        };
        let answer = page.await;
        self.page = None;
        match answer {
            Ok(response) => {
                self.earlier = response.earlier;
                DaemonView::History(Ok(response.events))
            }
            Err(error) => {
                self.failed = true;
                self.intent = None;
                DaemonView::History(Err(error))
            }
        }
    }
}

impl DaemonSession {
    pub(in crate::tui) fn has_earlier(&self) -> bool {
        self.attachment()
            .is_some_and(|a| a.history.earlier.is_some())
    }

    pub(in crate::tui) fn loading(&self) -> Option<Load> {
        self.attachment()?.history.intent
    }

    pub(in crate::tui) fn cancel_history(&mut self) {
        if let Following::Attached(a) = &mut self.following {
            a.history.intent = None;
        }
    }

    pub(in crate::tui) fn load_history(&mut self, intent: Load) {
        let Ok(link) = self.live_link() else { return };
        let Following::Attached(a) = &mut self.following else {
            return;
        };
        let history = &mut a.history;
        let Some(through) = &history.earlier else {
            return;
        };
        if history.failed && intent == Load::Search {
            return;
        }
        history.failed = false;
        history.intent = Some(intent);
        if history.page.is_some() {
            return;
        }
        let params = SessionHistoryParams::new(a.id.clone(), through.clone(), PAGE_BYTES);
        history.page = Some(Box::pin(async move {
            ask_on::<SessionHistory>(&link, &params)
                .await
                .map_err(|error| match error.error_code() {
                    Some(ErrorCode::ConversationMoved) => {
                        "this chat was rewound; reopen it to see its current state".into()
                    }
                    _ => format!("could not load earlier messages: {error}; scroll up to retry"),
                })
        }));
    }

    /// Reuse replay's card and message translation without observing a live
    /// sequence number, opening a request, or replacing a running tool.
    pub(in crate::tui) fn historical_views(
        &self,
        page: Vec<rho_protocol::HistoryEvent>,
    ) -> Vec<DaemonView> {
        let Some(a) = self.attachment() else {
            return Vec::new();
        };
        let mut events = DaemonEvents::of(&a.id, &a.workspace);
        events.replay(Replay::Reset);
        events.attached(
            Vec::new(),
            JobState::Idle,
            /*turn*/ None,
            /*turn_since*/ None,
            /*launch*/ None,
        );
        page.into_iter()
            .flat_map(|item| {
                events.display(
                    item.event,
                    item.origin,
                    item.notification.as_deref(),
                    item.about,
                )
            })
            .collect()
    }
}
