//! A watch's follow of a session on a remote, or on a machine linked with
//! this one: the remote's `wait`, or the daemon's `wait` of the linked
//! machine's session ([`MeshWaits`]), called again and again from the
//! cursor it returns, which reports each new reason the session is done,
//! as a follow of this server's daemon does.
//!
//! Each `wait` reads the remote as it is configured then, so a `rho mcp
//! remote add` that rotated its secret or moved it applies to the watches
//! already running. A remote it cannot reach, or that refuses the secret,
//! as for a moment while `rho mcp remote add` rotates it, is tried again on
//! [`REACH_RETRY`], so one that reboots is followed again once it is back.
//! A remote that answers the call with an error, as for a session it does
//! not know, or that was removed, ends the watch, as the same answers from
//! this server's daemon do.
//!
//! Some answers come back with nothing new: a session waiting for a person
//! repeats the news it was done with at once, and a `wait` that ends with
//! `done: false` from the same cursor, as when the remote's daemon dropped
//! its follow or the turn was quiet throughout, has nothing to resume from.
//! Both are asked again only after [`IDLE_POLL`]. Everything outside the loop is a
//! [`RemoteWaits`] method, so tests run it against a scripted remote.
//!
//! A linked machine that is asleep or unreachable is asked again for as
//! long as it stays so, at gaps that grow to the schedule's longest: it
//! comes back. The watch shows why it waits meanwhile, which `rho mcp
//! webhook list` prints. One that is no longer linked ends the watch, and
//! the webhook is told why ([`Denied::Detach`]).

use std::{future::Future, time::Duration};

use rho_protocol::{ClientEnvironment, ControlFailureKind, SessionId};

use super::{book::Key, delivery::RetrySchedule, lock, watcher::Denied, Watches};
use crate::app::session_policy::Limits;
use crate::session::command::{
    params::{wait_arguments, WaitResult, MAX_WAIT_SECS},
    Action,
};
use crate::{
    app::{
        mcp_server::{
            control::ActError,
            lasts::Lasts,
            remotes::{self, Asked, RemoteError, RemoteSet},
            token_store::Accounts,
            tokens::TokenSet,
        },
        session_control::{NewsKey, OutsideCaller},
    },
    caller_context::CallerContext,
};

/// How long a follow waits before it asks again when a `wait` answered at
/// once with nothing new.
//
// A person answering takes seconds at least, and the next `wait` follows
// the turn they start from the cursor, so its news is not missed, only
// reported up to this late when the session settles within it. At ten
// seconds a waiting watch costs the remote one connection that often.
const IDLE_POLL: Duration = Duration::from_secs(10);

/// When a follow asks an unreachable remote again: gaps doubling from two
/// seconds to a minute, for an hour of gaps. Past it the watch stalls,
/// with the error `rho mcp webhook list` shows, until the server restarts
/// or the session is watched again.
//
// A reboot or a network change takes minutes; an hour also outlasts a
// slow update. Capping the gap at a minute finds a remote back within one,
// at about sixty connection attempts an hour; each one that hangs adds at
// most the call's own timeout, 70 s, to the hour.
pub(super) const REACH_RETRY: RetrySchedule = RetrySchedule {
    first_gap: Duration::from_secs(2),
    max_gap: Duration::from_secs(60),
    horizon: Duration::from_secs(60 * 60),
};

/// How long one `wait` of a linked machine's session waits.
//
// Under the router's `PEER_TIMEOUT` (10 s), which a caller's own `wait` or
// `read` of the session waits for its turn to observe it over the link,
// where one observer of a session reads at a time: a watch's `wait` lets
// go of it first, so a caller is never told the session is busy for a
// watch's sake. Each costs one request over the link while the session
// does not settle, and the cursor it returns resumes the next.
const MESH_WAIT_SECS: u64 = 5;

/// Why one `wait` on the remote failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum WaitFailed {
    /// Asking again may work: why.
    Again(String),
    /// Its machine cannot be reached now, as while it sleeps: why. Asked
    /// again for as long as it stays so.
    Away(String),
    /// Another call reads the session over its link now: asked again after
    /// [`IDLE_POLL`].
    Busy,
    /// It never will, for this session: why.
    Ended(String),
    /// Its machine is out of reach for good, as once no longer linked:
    /// why, which the webhook is told.
    Detached(String),
}

impl From<RemoteError> for WaitFailed {
    /// A refused secret may answer later: `rho mcp remote add` rotates the
    /// remote's token before it saves the new secret here, and a `wait`
    /// between the two is refused. So may an error the remote answers with,
    /// as with its daemon down, unless it says the error lasts, as when
    /// the session is one it does not know: that ends the follow, as the
    /// same answer from this server's daemon does.
    fn from(error: RemoteError) -> Self {
        match error {
            RemoteError::Unreachable { .. }
            | RemoteError::Refused { .. }
            | RemoteError::Failed {
                lasts: Lasts::ForNow,
                ..
            } => Self::Again(error.to_string()),
            RemoteError::Failed {
                lasts: Lasts::ForGood,
                ..
            } => Self::Ended(error.to_string()),
        }
    }
}

/// The remote as a follow sees it. The server's reads the remote's
/// configuration and calls its `wait`; tests script both.
pub(super) trait RemoteWaits: Send + Sync {
    /// One `wait` on the session, as long as one may, from `cursor`.
    fn wait(
        &self,
        cursor: Option<&str>,
    ) -> impl Future<Output = Result<WaitResult, WaitFailed>> + Send;

    fn sleep(&self, gap: Duration) -> impl Future<Output = ()> + Send;

    /// Keeps why the follow waits for the session's machine, `None` once
    /// it answers again, returning once kept.
    fn waiting(&self, why: Option<&str>) -> impl Future<Output = ()> + Send;
}

/// A follow of one session on a remote.
pub(super) struct RemoteFollow<W> {
    waits: W,
    schedule: RetrySchedule,
    /// The cursor the last `wait` returned.
    cursor: Option<String>,
    /// The news last reported, while the session stays done with it.
    reported: Option<NewsKey>,
    /// Why its machine is out of reach, while it is.
    away: Option<String>,
}

impl<W: RemoteWaits> RemoteFollow<W> {
    pub(super) fn new(waits: W, schedule: RetrySchedule) -> Self {
        Self {
            waits,
            schedule,
            cursor: None,
            reported: None,
            away: None,
        }
    }

    /// The session's next news, the first being where it is when it is
    /// done already; or why the follow cannot go on.
    pub(super) async fn next(&mut self) -> Result<WaitResult, Denied> {
        let mut gaps = self.schedule.gaps();
        let mut attempts: u32 = 0;
        let mut away_gap = self.schedule.first_gap;
        loop {
            attempts += 1;
            let news = match self.waits.wait(self.cursor.as_deref()).await {
                Ok(news) => news,
                Err(WaitFailed::Again(why)) => match gaps.next() {
                    Some(gap) => {
                        self.waits.sleep(gap).await;
                        continue;
                    }
                    None => return Err(Denied::Stall(format!("{why}, after {attempts} attempts"))),
                },
                Err(WaitFailed::Away(why)) => {
                    if self.away.as_ref() != Some(&why) {
                        self.waits.waiting(Some(&why)).await;
                        self.away = Some(why);
                    }
                    self.waits.sleep(away_gap).await;
                    away_gap = (away_gap * 2).min(self.schedule.max_gap);
                    continue;
                }
                Err(WaitFailed::Busy) => {
                    self.waits.sleep(IDLE_POLL).await;
                    continue;
                }
                Err(WaitFailed::Ended(why)) => return Err(Denied::Drop(why)),
                Err(WaitFailed::Detached(why)) => return Err(Denied::Detach(why)),
            };
            if self.away.take().is_some() {
                self.waits.waiting(None).await;
            }
            gaps = self.schedule.gaps();
            attempts = 0;
            away_gap = self.schedule.first_gap;
            let moved = news.cursor.is_some() && news.cursor != self.cursor;
            if moved {
                self.cursor.clone_from(&news.cursor);
            }
            if !news.done {
                // What it was done with is news again once it is not.
                self.reported = None;
                if !moved {
                    self.waits.sleep(IDLE_POLL).await;
                }
                continue;
            }
            let key = NewsKey::of(&news);
            if self.reported.as_ref() == Some(&key) {
                self.waits.sleep(IDLE_POLL).await;
                continue;
            }
            self.reported = Some(key);
            return Ok(news);
        }
    }
}

/// The server's [`RemoteWaits`]: remote `server`'s `wait` on `session`.
pub(super) struct ServerWaits {
    /// Where the remotes are.
    pub(super) accounts: Accounts,
    pub(super) server: String,
    pub(super) session: SessionId,
}

impl RemoteWaits for ServerWaits {
    async fn wait(&self, cursor: Option<&str>) -> Result<WaitResult, WaitFailed> {
        let remotes = self
            .accounts
            .load_fresh::<RemoteSet>()
            .await
            .map_err(|error| WaitFailed::Again(format!("{error:#}")))?;
        let remote = remotes.require(&self.server).map_err(WaitFailed::Ended)?;
        // A read on nobody's turn: the remote's token for the hub decides.
        remotes::wait(
            remote,
            &self.session,
            MAX_WAIT_SECS,
            cursor,
            &CallerContext::ROOT,
            Asked::ByWatch,
        )
        .await
        .map_err(WaitFailed::from)
    }

    async fn sleep(&self, gap: Duration) {
        tokio::time::sleep(gap).await;
    }

    /// A remote that cannot be reached is retried on its schedule, and
    /// shows nothing meanwhile.
    async fn waiting(&self, _why: Option<&str>) {}
}

/// The server's [`RemoteWaits`] of a session of a machine linked with this
/// one: this machine's daemon's `wait` of it, as the watch's token, which
/// holds every `wait` to the token's reach on that machine and that
/// machine's grant to this one. It never starts a daemon a person stopped.
pub(super) struct MeshWaits {
    pub(super) watches: std::sync::Arc<Watches>,
    pub(super) key: Key,
    pub(super) generation: u64,
}

impl RemoteWaits for MeshWaits {
    async fn wait(&self, cursor: Option<&str>) -> Result<WaitResult, WaitFailed> {
        let (token, session) = &self.key;
        let tokens = self
            .watches
            .accounts
            .load_fresh::<TokenSet>()
            .await
            .map_err(|error| WaitFailed::Again(format!("{error:#}")))?;
        let Some(record) = tokens.tokens.iter().find(|record| &record.name == token) else {
            return Err(WaitFailed::Ended(format!("token {token:?} was revoked")));
        };
        let caller = OutsideCaller::new(
            record.grant(),
            &CallerContext::ROOT,
            ClientEnvironment::default(),
            Limits::NONE,
        );
        let arguments = wait_arguments(session, MESH_WAIT_SECS, cursor);
        let waited = self
            .watches
            .control
            .running_only()
            .call(&caller, Action::Wait, arguments)
            .await
            .map_err(mesh_failed)?;
        // Another version's answer, perhaps: the next one may parse.
        serde_json::from_value(waited).map_err(|error| {
            WaitFailed::Again(format!(
                "the daemon's `wait` answered something else: {error}"
            ))
        })
    }

    async fn sleep(&self, gap: Duration) {
        tokio::time::sleep(gap).await;
    }

    async fn waiting(&self, why: Option<&str>) {
        let snapshot = {
            let mut state = lock(&self.watches.state);
            if !state.book.apply_waiting(&self.key, self.generation, why) {
                return;
            }
            state.book.snapshot()
        };
        self.watches.save(snapshot).await;
    }
}

/// What a failed `wait` of a linked machine's session means to its follow.
fn mesh_failed(error: ActError) -> WaitFailed {
    let ActError::Failed { kind, message } = error else {
        // This machine's daemon is down, or predates the server: it comes
        // back, or restarts.
        return WaitFailed::Again(error.to_string());
    };
    match kind {
        ControlFailureKind::MachineUnavailable => WaitFailed::Away(message),
        ControlFailureKind::Busy => WaitFailed::Busy,
        ControlFailureKind::MachineRefused => WaitFailed::Detached(message),
        ControlFailureKind::Refused | ControlFailureKind::UnknownSession => {
            WaitFailed::Ended(message)
        }
        ControlFailureKind::Invalid
        | ControlFailureKind::NotSteerable
        | ControlFailureKind::PeerConversationLimit
        | ControlFailureKind::Daemon
        | ControlFailureKind::Unknown => WaitFailed::Again(message),
        // A kind of a later rho-protocol, which this build never reads.
        _ => WaitFailed::Again(message),
    }
}

#[cfg(test)]
#[path = "remote_follow_tests.rs"]
mod tests;
