//! The unloaded prefix belongs to the attachment, not its live stream cursor.
//! Replacing it on reset also drops any request against the previous document.
use std::{future::Future, pin::Pin};

use super::{
    DaemonEvents, DaemonLaunch, DaemonSession, DaemonView, Following, SessionAttachParams,
};
use crate::tui::{daemon_failure::ask_on, TerminalScreen};
use rho_protocol::{
    methods::SessionHistory, EntryId, ErrorCode, ReplayWindow, SessionHistoryParams,
    SessionHistoryResponse, SessionSetup,
};

// The window Rho UI uses: #2242 measured whole resets taking minutes on
// slow links, versus about five seconds for this window even at p99.
const PAGE_BYTES: u64 = 64 * 1024;

impl DaemonLaunch {
    /// The setup to attach with again, or to fork with, once the session has
    /// the launch's `--add-dir` directories: it keeps its own, without those
    /// the person has since removed, which the launch's would bring back.
    pub(in crate::tui) fn setup_again(&self) -> SessionSetup {
        SessionSetup {
            additional_directories: Vec::new(),
            ..self.setup.clone()
        }
    }

    pub(super) fn attach_query(&self, params: SessionAttachParams) -> SessionAttachParams {
        let query = params;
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
    read: Read,
}

#[derive(Default)]
enum Read {
    #[default]
    Idle,
    Loading {
        page: Page,
        intent: Option<Load>,
    },
    Failed,
}

impl History {
    pub(super) fn new(earlier: Option<EntryId>) -> Self {
        Self {
            earlier,
            ..Self::default()
        }
    }

    pub(super) async fn next(&mut self, live: &DaemonEvents) -> DaemonView {
        let Read::Loading { page, intent } = &mut self.read else {
            return std::future::pending().await;
        };
        let answer = page.await;
        let intent = *intent;
        let page = match answer {
            Ok(response) => {
                self.read = Read::Idle;
                self.earlier = response.earlier;
                let mut events = live.history_page();
                let views = response
                    .events
                    .into_iter()
                    .flat_map(|item| {
                        events.display(
                            item.event,
                            item.origin,
                            item.notification.as_deref(),
                            item.about,
                        )
                    })
                    .collect();
                Ok(views)
            }
            Err(error) => {
                self.read = Read::Failed;
                Err(error)
            }
        };
        DaemonView::History { page, intent }
    }
}

impl DaemonSession {
    pub(in crate::tui) fn has_earlier(&self) -> bool {
        self.attachment()
            .is_some_and(|a| a.history.earlier.is_some())
    }

    pub(in crate::tui) fn loading(&self) -> Option<Load> {
        match &self.attachment()?.history.read {
            Read::Loading { intent, .. } => *intent,
            Read::Idle | Read::Failed => None,
        }
    }

    pub(in crate::tui) fn history_failed(&self) -> bool {
        self.attachment()
            .is_some_and(|a| matches!(a.history.read, Read::Failed))
    }

    pub(in crate::tui) fn cancel_history(&mut self) {
        let Following::Attached(a) = &mut self.following else {
            return;
        };
        if let Read::Loading { intent, .. } = &mut a.history.read {
            *intent = None;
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
        match &mut history.read {
            Read::Failed if intent == Load::Search => return,
            Read::Loading {
                intent: current, ..
            } => {
                *current = Some(intent);
                return;
            }
            Read::Idle | Read::Failed => {}
        }
        let params = SessionHistoryParams::new(a.id.clone(), through.clone(), PAGE_BYTES);
        history.read = Read::Loading {
            intent: Some(intent),
            page: Box::pin(async move {
                ask_on::<SessionHistory>(&link, &params)
                    .await
                    .map_err(|error| match error.error_code() {
                        Some(ErrorCode::ConversationMoved) => {
                            "this chat was rewound; reopen it to see its current state".into()
                        }
                        _ => {
                            format!("could not load earlier messages: {error}; scroll up to retry")
                        }
                    })
            }),
        };
    }
}
