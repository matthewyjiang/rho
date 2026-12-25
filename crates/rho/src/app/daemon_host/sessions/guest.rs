//! A single guest grant follows one in-memory session. No open, attach or resume path.

mod install;
mod pack;
mod server;

use rho_protocol::{
    Caller, ContentBlock, ErrorCode, GuestAccess, GuestCreateParams, GuestCreateResponse,
    GuestGrant, GuestStatusResponse, PromptAuthor, PromptedBy, RpcError, TurnId,
};
use rho_sdk::CancellationToken;
use std::{
    path::PathBuf,
    sync::{Arc, Weak},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{net::TcpListener, sync::Mutex, task::JoinHandle};
use uuid::Uuid;

use super::{
    mode_cap,
    queue::{Message, Owner},
    reopen::parse_session,
    Entered, KeyDigest, LoadedSession, OpenWith, Sessions, TurnTask,
};
use crate::app::{
    bot::Asker,
    daemon_http::{bridge_store, tokens::DaemonTokenSet},
    http_guard::sha256_hex,
    prompt_content::Prompt,
    pull_requests::unix_ms,
};
pub(in crate::app::daemon_host) use install::GuestInstalls;
use pack::Pack;

const ADDRESS: &str = "127.0.0.1:8788";
const LIFETIME: Duration = Duration::from_hours(1);
pub(super) const MAX_TEXT: usize = 200 << 10;

#[derive(Default)]
pub(super) struct Sharing {
    active: Mutex<Option<Listener>>,
    /// Held while the pack is read, or replaced by an install.
    loading: Arc<Mutex<()>>,
}

struct Listener {
    grant: Arc<Grant>,
    task: JoinHandle<()>,
}

struct Grant {
    info: GuestGrant,
    device: Option<Arc<Device>>,
    sessions: Weak<Sessions>,
    session: Weak<LoadedSession>,
    end: CancellationToken,
    deadline: Instant,
    expires: SystemTime,
}

struct Device {
    home: PathBuf,
    name: String,
    generation: String,
}

impl Device {
    async fn valid(self: &Arc<Self>) -> bool {
        let device = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            let Ok(Some(store)) = bridge_store::open_recorded(&device.home) else {
                return false;
            };
            DaemonTokenSet::load(store.as_ref()).is_ok_and(|set| {
                set.secret_hash(&device.name)
                    .is_some_and(|hash| sha256_hex(hash) == device.generation)
            })
        })
        .await
        .unwrap_or(false)
    }
}

/// Where a guest link listens: [`ADDRESS`]. A debug build listens on
/// `RHO_TUI_TEST_GUEST_ADDRESS` instead when it is set, so test runs at the
/// same time on one machine don't meet on one port.
fn address() -> String {
    #[cfg(debug_assertions)]
    if let Ok(address) = std::env::var("RHO_TUI_TEST_GUEST_ADDRESS") {
        return address;
    }
    ADDRESS.into()
}

fn refused(reason: impl Into<String>) -> RpcError {
    RpcError::new(ErrorCode::InvalidParams, reason.into())
}

impl Sessions {
    pub(in crate::app::daemon_host) async fn guest_create(
        self: &Arc<Self>,
        caller: Caller,
        params: GuestCreateParams,
    ) -> Result<GuestCreateResponse, RpcError> {
        let GuestCreateParams {
            session,
            origin,
            access,
            ..
        } = params;
        let address = address();
        let origin = origin.trim();
        let origin = origin.strip_suffix('/').unwrap_or(origin);
        if origin != format!("http://{address}")
            && !url::Url::parse(origin).is_ok_and(|url| {
                url.scheme() == "https" && url.origin().ascii_serialization() == origin
            })
        {
            return Err(refused(format!(
                "Enter a dedicated HTTPS origin or http://{address}"
            )));
        }
        if !matches!(access, GuestAccess::View | GuestAccess::Prompt) {
            return Err(refused("Unknown guest access"));
        }
        let id = parse_session(&session)?;
        let target = self
            .loaded()
            .get(&id)
            .cloned()
            .ok_or_else(|| refused("Open the session before sharing it"))?;
        let _loading = self.sharing.loading.lock().await;
        self.refuse_when_stopping()?;
        let pack = Pack::load(&self.rho_home).await.map_err(refused)?;
        let device = if let Some(name) = caller.bridge_device() {
            let device = Arc::new(Device {
                home: self.rho_home.clone(),
                name: name.into(),
                generation: caller
                    .bridge_generation()
                    .ok_or_else(|| refused("Upgrade and reconnect the Rho bridge to share"))?
                    .into(),
            });
            if !device.valid().await {
                return Err(refused("Reconnect with a current device credential"));
            }
            Some(device)
        } else {
            None
        };
        let mut active = self.sharing.active.lock().await;
        if let Some(current) = active.as_ref() {
            if current.grant.open() && !current.task.is_finished() {
                return Err(refused(
                    "Revoke the current guest link before sharing again",
                ));
            }
            current.grant.end.cancel();
            if let Some(old) = active.take() {
                let _ = old.task.await;
            }
        }
        let socket = TcpListener::bind(&address)
            .await
            .map_err(|e| refused(format!("Can't listen on {address}: {e}")))?;
        let mut turn = target
            .enter()
            .ok_or_else(|| refused("Session unloaded while starting guest sharing"))?;
        if target.runtime != crate::agent::AgentRuntime::Rho {
            return Err(refused("Only a native Rho session has verified guest text"));
        }
        if access == GuestAccess::Prompt {
            target.guest_job()?;
        }
        self.refuse_when_stopping()?;
        let expires = SystemTime::now() + LIFETIME;
        let info = GuestGrant::new(
            Uuid::new_v4().to_string(),
            session,
            origin.into(),
            access,
            expires
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        );
        let grant = Arc::new(Grant {
            info: info.clone(),
            session: Arc::downgrade(&target),
            sessions: Arc::downgrade(self),
            device,
            end: CancellationToken::new(),
            expires,
            deadline: Instant::now() + LIFETIME,
        });
        turn.guest = Some(grant.end.clone());
        let token = crate::app::http_guard::new_secret("");
        let url = format!("{origin}/guest#{token}");
        let task = tokio::spawn(server::serve(socket, pack, Arc::clone(&grant), token));
        *active = Some(Listener { grant, task });
        Ok(GuestCreateResponse::new(info, url))
    }

    pub(in crate::app::daemon_host) async fn guest_status(&self) -> GuestStatusResponse {
        let _loading = self.sharing.loading.lock().await;
        let pack_error = Pack::load(&self.rho_home).await.err();
        let active = self.sharing.active.lock().await;
        let active = active
            .as_ref()
            .filter(|l| l.grant.open() && !l.task.is_finished())
            .map(|l| l.grant.info.clone());
        GuestStatusResponse::new(active, pack_error)
    }

    /// The installs of the pack these sessions are shared with, which
    /// `stop` cuts short.
    pub(in crate::app::daemon_host) fn guest_installs(
        &self,
        stop: CancellationToken,
    ) -> GuestInstalls {
        GuestInstalls::new(&self.rho_home, Arc::clone(&self.sharing.loading), stop)
    }

    pub(in crate::app::daemon_host) async fn guest_revoke(&self, id: Option<&str>) {
        let mut active = self.sharing.active.lock().await;
        if let Some(listener) = active
            .as_mut()
            .filter(|l| id.is_none_or(|id| id == l.grant.info.id))
        {
            listener.grant.end.cancel();
            let _ = (&mut listener.task).await;
            *active = None;
        }
    }
}

impl LoadedSession {
    fn guest_job(&self) -> Result<super::JobRecord, RpcError> {
        self.jobs
            .get(&self.job)
            .filter(|job| {
                job.parent.is_none()
                    && job.parent_address.is_none()
                    && job.started_by_machine.is_none()
            })
            .ok_or_else(|| {
                refused("Use view-only sharing for a session started by another job or machine")
            })
    }
}

impl Grant {
    fn open(&self) -> bool {
        self.sessions
            .upgrade()
            .is_some_and(|s| !s.stopping.is_cancelled())
            && !self.end.is_cancelled()
            && SystemTime::now() < self.expires
            && Instant::now() < self.deadline
    }

    async fn authorized(&self) -> bool {
        if let Some(device) = &self.device {
            if !device.valid().await {
                self.end.cancel();
            }
        }
        self.open()
    }

    async fn prompt(&self, text: &str) -> Result<(), server::Denied> {
        use server::Denied::{Busy, Closed};
        if self.info.access != GuestAccess::Prompt {
            return Err(Closed);
        }
        if text.trim().is_empty() {
            return Err(Busy);
        }
        let content = [ContentBlock::Text {
            text: format!("Guest: {text}"),
        }];
        let prompt = Prompt::parse(&content).map_err(|_| Busy)?;
        let sessions = self.sessions.upgrade().ok_or(Closed)?;
        let session = self.session.upgrade().ok_or(Closed)?;
        let (started, message) = {
            let mut turn = session.enter().ok_or(Closed)?;
            if turn.hold.is_some()
                || turn.active.is_some()
                || !session.feed.live().inputs.is_empty()
                || session.queue.runs_on()
                || session.engine.try_lock().is_err()
            {
                return Err(Busy);
            }
            let job = session.guest_job().map_err(|_| Closed)?;
            if job.state.in_progress() {
                return Err(Busy);
            }
            if let Some(cap) = job.grant.scope.max_mode {
                mode_cap::refuse_above(&session, &turn, cap).map_err(|_| Busy)?;
            }
            let with = OpenWith::of_open(&session, job.grant);
            let message = Arc::new(Message {
                turn: TurnId::new(Uuid::new_v4().hyphenated().to_string()),
                earlier: Vec::new(),
                key: KeyDigest::random(),
                content: content.to_vec(),
                author: PromptAuthor::Person,
                owner: Owner::Person,
                shell_of: None,
                triggered: false,
                written_by: None,
                grant: with.grant.clone(),
                timeout_ms: None,
                answers: false,
                unattended: false,
                kept: false,
                owed: false,
                sent_ms: unix_ms(),
                brought: None,
                claim: None,
            });
            // Revoke takes this same lock before cancellation. Never wait on it:
            // it may be joining this very connection.
            let _admission = sessions.sharing.active.try_lock().map_err(|_| Busy)?;
            // The bot's session has nobody but its askers and its owner.
            if !self.open() || session.bot.is_some() {
                return Err(Closed);
            }
            let Entered::Started(started) = sessions
                .start_turn(
                    &session,
                    &mut turn,
                    &with,
                    Some(&message),
                    /*limit*/ None,
                    Some(PromptedBy::Person),
                )
                .map_err(|_| Busy)?
            else {
                return Err(Busy);
            };
            sessions.background_history.prompted(&session.id);
            session.show_until_titled(&content);
            session.feed.person_prompt(&content);
            (started, message)
        };
        let sent = started.receipt();
        TurnTask {
            session,
            turn: started,
            stopping: sessions.stopping.clone(),
            pull_requests: sessions.pull_requests.at_turn_end(),
        }
        // A guest is not the owner.
        .spawn(prompt, message, Asker::Other);
        sessions
            .answer_prompt(sent, /*sent_again*/ false)
            .await
            .map(|_| ())
            .map_err(|_| server::Denied::Unknown)
    }
}

#[cfg(test)]
#[path = "guest_tests.rs"]
mod tests;
