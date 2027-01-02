//! What the TUI follows its session on: the attachment as it lives, comes
//! back, or ends.
//!
//! A session whose daemon stopped, or whose connection was lost, says so
//! once and waits: when a daemon runs again it attaches there by itself, as
//! after a restart. The wait never starts one, so a daemon the person
//! stopped stays stopped until they send a message, or run a command that
//! reads the session, which [`DaemonSession::reopen`] starts one for. A
//! session the daemon ended for good, as one deleted, says that and is not
//! attached again.

use rho_protocol::{DetachReason, SessionQueue};
use rho_sdk::CancellationToken;

use super::{
    auth, begin_replay,
    relink::{refused, Reattach, Reattached, Relink, Relinked, Until},
    settings_loaded, tool_sources, DaemonSession, Following, Target, ToolSources, LOST,
};
use crate::tui::{
    daemon_events::{DaemonView, LoginUpdate, Rest, TurnState},
    daemon_failure::failed,
    daemon_requests::DaemonRequests,
    turn_end::TurnEnd,
};

const STOPPED: &str = "the rho daemon stopped";
const DELETED: &str = "the session was deleted";
const DETACHED: &str = "the rho daemon detached this client";
const REFUSED: &str = "the rho daemon did not take the session back";

/// Whether an opened session is followed now.
pub(super) enum Follow {
    /// Its events arrive.
    Live,
    /// Attaching again: after it lagged, or once its restarting daemon
    /// answers. Kept across cancelled `next_views` waits; never restart an
    /// attach merely because the TUI handled a key or redrew.
    Reattaching(Reattach),
    /// Not followed until a daemon runs again.
    Stopped(Stopped),
    /// Over for good, for this reason.
    Ended(&'static str),
}

/// A session whose daemon is gone.
pub(super) struct Stopped {
    /// Why its requests are refused meanwhile.
    why: &'static str,
    /// Attaches it again once a daemon runs. Kept as
    /// [`Follow::Reattaching`]'s is.
    back: Reattach,
    /// Has `back` start a daemon.
    wanted: CancellationToken,
}

impl Stopped {
    /// What the daemon that runs again answered the attach. Cancel-safe,
    /// but not to be called again once it returned.
    pub(super) async fn back(&mut self) -> anyhow::Result<Reattached> {
        (&mut self.back).await
    }
}

/// How the TUI came to follow the session no more.
pub(super) enum EndedLink {
    /// The daemon ended it for good, for this reason.
    Over(&'static str),
    /// The daemon is gone, as `why` says; `row` shows it.
    Away {
        why: &'static str,
        /// How that ended a turn under way, if the TUI can tell.
        turn: Option<TurnEnd>,
        row: Option<Box<DaemonView>>,
        until: Until,
    },
}

impl EndedLink {
    /// The connection closed unannounced, as when the daemon was killed.
    pub(super) fn lost() -> Self {
        Self::Away {
            why: LOST,
            turn: None,
            row: Some(Box::new(DaemonView::Error(LOST.into()))),
            until: Until::Runs,
        }
    }

    /// The daemon detached the session for `reason`, neither of those that
    /// reattach at once (`Lagged` and `Restarting`).
    pub(super) fn detached(reason: DetachReason) -> Self {
        match reason {
            DetachReason::DaemonStopping => Self::Away {
                why: STOPPED,
                turn: Some(TurnEnd::Stopped),
                row: Some(Box::new(DaemonView::Notice(STOPPED.into()))),
                until: Until::Runs,
            },
            DetachReason::Deleted => Self::Over(DELETED),
            // `Unknown`, or a reason a newer daemon sends.
            _ => Self::Over(DETACHED),
        }
    }

    /// The session could not attach again, for `error`, which `row` shows. A
    /// daemon that refused it would refuse it again, so only a message has
    /// it asked once more.
    fn not_reattached(error: &anyhow::Error, row: Option<DaemonView>) -> Self {
        let (why, until) = if refused(error) {
            (REFUSED, Until::Wanted)
        } else {
            (LOST, Until::Runs)
        };
        Self::Away {
            why,
            turn: None,
            row: row.map(Box::new),
            until,
        }
    }
}

/// An attachment that came back.
struct Back {
    views: Vec<DaemonView>,
    came_back: CameBack,
}

/// How an open session is there for what the person asks of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::tui) enum CameBack {
    /// It was followed all along, or came back with its conversation.
    AsItWas,
    /// Never saved, so its conversation went with the daemon: this is a new
    /// session in its place.
    WithoutConversation,
}

impl DaemonSession {
    /// Why the TUI does not follow the opened session, if it does not;
    /// requests about it are refused so.
    pub(in crate::tui) fn why_ended(&self) -> Option<&'static str> {
        match &self.attachment()?.follow {
            Follow::Live | Follow::Reattaching(_) => None,
            Follow::Stopped(stopped) => Some(stopped.why),
            Follow::Ended(why) => Some(why),
        }
    }

    /// Whether the TUI does not follow the opened session, for now or for
    /// good; one not opened yet never ended.
    pub(in crate::tui) fn ended(&self) -> bool {
        self.why_ended().is_some()
    }

    /// Attaches a session whose daemon stopped again, starting a daemon when
    /// none runs; nothing for any other. Once this returns, what it showed
    /// waits for [`Self::take_views`].
    pub(in crate::tui) async fn reopen(&mut self) -> anyhow::Result<CameBack> {
        // The daemon may have stopped since the TUI last read.
        let views = self.take_views();
        self.pending.extend(views);
        let Following::Attached(attachment) = &mut self.following else {
            return Ok(CameBack::AsItWas);
        };
        let Follow::Stopped(stopped) = &mut attachment.follow else {
            return Ok(CameBack::AsItWas);
        };
        stopped.wanted.cancel();
        match stopped.back().await {
            Ok(reattached) => {
                let back = self.take_back(reattached);
                self.pending.extend(back.views);
                Ok(back.came_back)
            }
            Err(error) => {
                let views = self.unfollow(EndedLink::not_reattached(&error, /*row*/ None));
                self.pending.extend(views);
                Err(error)
            }
        }
    }

    /// Waits for the reattach under way after a lag or a restart, if any,
    /// and takes over the attachment it came back with; the views to show,
    /// `pending` first.
    pub(super) async fn finish_reattach(&mut self) -> Option<Vec<DaemonView>> {
        let Following::Attached(attachment) = &mut self.following else {
            return None;
        };
        let Follow::Reattaching(reattach) = &mut attachment.follow else {
            return None;
        };
        let reattached = reattach.await;
        let mut views = std::mem::take(&mut self.pending);
        views.extend(self.reattached(reattached));
        Some(views)
    }

    /// Takes over the attachment a reattach came back with, or waits for
    /// another when it failed.
    pub(super) fn reattached(&mut self, reattached: anyhow::Result<Reattached>) -> Vec<DaemonView> {
        match reattached {
            Ok(reattached) => self.take_back(reattached).views,
            Err(error) => {
                let row =
                    DaemonView::Error(failed("could not reattach the daemon session", &error));
                self.unfollow(EndedLink::not_reattached(&error, Some(row)))
            }
        }
    }

    fn take_back(&mut self, reattached: Reattached) -> Back {
        let Reattached { answer, relinked } = reattached;
        let mut views = Vec::new();
        let mut came_back = CameBack::AsItWas;
        let mut not_kept = None;
        let mut skew = None;
        let Following::Attached(attachment) = &mut self.following else {
            unreachable!("only an opened session reattaches");
        };
        attachment.follow = Follow::Live;
        if let Some(Relinked {
            link,
            routed,
            session,
            settings_changes,
            settings,
            tool_sources,
            lost_model,
        }) = relinked
        {
            not_kept = lost_model;
            self.settings_changes = settings_changes;
            views.push(settings_loaded(settings));
            let status = format!("reconnected to rho daemon {}", link.daemon().version);
            views.push(DaemonView::Reconnected(if session == attachment.id {
                status
            } else {
                // It had saved nothing the restarted daemon could reopen.
                format!("{status} (new session)")
            }));
            if session != attachment.id {
                // A new one in its place, which has none of the prompts and
                // context the other took.
                let took_rows = self
                    .requests
                    .as_ref()
                    .is_some_and(DaemonRequests::take_saved_rows);
                if std::mem::take(&mut attachment.saved) || took_rows {
                    came_back = CameBack::WithoutConversation;
                }
            }
            attachment.id = session.clone();
            attachment.routed = routed;
            // A prompt waits again while the restarted daemon
            // loads the session's tool sources again.
            attachment.tool_source_watch = tool_sources::Watch::of(tool_sources, &link, &session);
            if attachment.tool_sources == ToolSources::Loading
                && tool_sources == ToolSources::Loaded
            {
                views.push(DaemonView::ToolSourcesLoaded);
            }
            attachment.tool_sources = tool_sources;
            skew = link.skew();
            self.target.send_replace(Target::Attached { link, session });
        }
        let response = &answer;
        attachment.position.reattached(response);
        if response.replay == rho_protocol::Replay::Reset {
            attachment.history = super::history::History::new(answer.earlier.clone());
        }
        attachment.options = Some(response.options.clone());
        attachment.saved |= response.title.is_some();
        attachment.workspace = response.workspace.clone();
        views.extend(begin_replay(
            &mut attachment.events,
            &answer,
            /*launch*/ None,
        ));
        // After the replay, which clears the transcript.
        if came_back == CameBack::WithoutConversation {
            views.push(DaemonView::Notice(
                    "this session was not saved, and its conversation went with the daemon; this is a new session".into(),
                ));
        }
        if let Some(lost_model) = not_kept {
            views.push(DaemonView::Notice(lost_model));
        }
        // The restarted daemon may still be another build.
        if let Some(skew) = skew {
            views.push(DaemonView::Notice(skew.to_string()));
        }
        Back { views, came_back }
    }

    /// The attachment is over, as `link` says: the TUI stops showing a turn
    /// and input requests it can no longer follow, says why, and waits for
    /// the daemon to run again if that brings the session back.
    pub(super) fn unfollow(&mut self, link: EndedLink) -> Vec<DaemonView> {
        let old = match self.target.send_replace(Target::Ended) {
            Target::Attached { link, .. } => Some(link),
            Target::Unopened | Target::Reconnecting | Target::Ended => None,
        };
        let end = match &link {
            EndedLink::Away { turn, .. } => *turn,
            EndedLink::Over(_) => None,
        };
        let mut views = vec![
            DaemonView::InputsReset,
            DaemonView::Turn(TurnState::Resting(Rest::Unfollowed, end)),
        ];
        let Following::Attached(attachment) = &mut self.following else {
            return views;
        };
        attachment.tool_source_watch = None;
        if std::mem::replace(&mut attachment.tool_sources, ToolSources::Loaded)
            == ToolSources::Loading
        {
            views.push(DaemonView::ToolSourcesLoaded);
        }
        let (follow, row) = match link {
            EndedLink::Over(why) => {
                // What a deleted session had waiting went with it.
                views.push(DaemonView::Queue(SessionQueue::default()));
                (Follow::Ended(why), Some(DaemonView::Error(why.into())))
            }
            EndedLink::Away {
                why, row, until, ..
            } => {
                let wanted = CancellationToken::new();
                let relink = Relink::of(
                    &self.daemon,
                    attachment,
                    &self.launch,
                    self.requests.as_ref(),
                );
                let back = Box::pin(relink.run_once_running(old, until, wanted.clone()));
                (
                    Follow::Stopped(Stopped { why, back, wanted }),
                    row.map(|row| *row),
                )
            }
        };
        attachment.follow = follow;
        views.extend(row);
        // Its connection is gone, and nothing reads its events now.
        // What it already sent still counts: a login that finished
        // before the connection went was saved.
        if self.logins.is_some() {
            let queued: Vec<_> = auth::take_logins(&mut self.logins).collect();
            let finished = queued
                .iter()
                .any(|update| matches!(update, LoginUpdate::Finished { .. }));
            views.extend(queued.into_iter().map(DaemonView::Login));
            self.logins = None;
            self.daemon.unroute_login();
            if !finished {
                views.push(DaemonView::Login(LoginUpdate::Lost));
            }
        }
        views
    }
}
