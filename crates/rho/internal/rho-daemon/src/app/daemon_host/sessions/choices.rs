//! A start snapshots the nearest local choice, not the feed. An edit
//! resolves, persists and publishes under the same lock. No transaction
//! waits for an engine or holds the loaded map across file I/O.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

use anyhow::Context;
use rho_protocol::{self as wire, ErrorCode, RpcError};
use rho_sdk::SessionId;
use tokio::sync::{Mutex, RwLock};

use super::{
    acp_turns::started, engine::Engine, mode_cap, open::Opening, options, store::store_blocking,
    LoadedSession, Sessions,
};
use crate::app::daemon_host::wire::session_to_wire;
use rho_other_agents::agent_runtime::AgentRuntime;
use rho_other_agents::grant_limits::ModeCap;
use rho_other_agents::permission::PermissionMode;
use rho_sessions::app::session_runtime::{
    ChildChoice, ChoiceEditor, ChoiceWrite, StartedMode, StartedSessions,
};
use rho_sessions::session::{child_choice::SavedChoice, Session as StoredSession};

#[path = "choices_edit.rs"]
mod edit;

#[derive(Default)]
pub(super) struct Transactions {
    // A delete must see even the children between binding and registration.
    pub(super) opening: RwLock<()>,
    pub(super) changes: Mutex<()>,
}

pub(super) enum LocalStarter {
    /// Admission must still find this starter to seed the first copy.
    New(SessionId),
    /// The client chose the mode for this start, not for its children.
    Explicit(SessionId),
    /// A saved follower can outlive its starter.
    Saved(SessionId),
}

impl LocalStarter {
    pub(super) fn id(&self) -> &SessionId {
        match self {
            Self::New(id) | Self::Explicit(id) | Self::Saved(id) => id,
        }
    }
}

impl Opening {
    /// A job can be new even when its session isn't. Keep the session's
    /// origin for refusal cleanup and for seeding its first follower copy.
    pub(super) fn admission(
        &self,
        starter: Option<SessionId>,
    ) -> (super::Freshness, Option<LocalStarter>) {
        use super::Freshness::{New, Reopened};
        match self {
            Self::New {
                asked_mode: Some(_),
                ..
            } => (New, starter.map(LocalStarter::Explicit)),
            Self::New {
                asked_mode: None, ..
            } => (New, starter.map(LocalStarter::New)),
            Self::Saved(_) => (Reopened, starter.map(LocalStarter::Saved)),
            Self::Fork(_) => (New, starter.map(LocalStarter::Saved)),
        }
    }
}

pub(super) struct Local {
    starter: Option<LocalStarter>,
    record: Record,
}

enum Record {
    Rho(ChoiceEditor),
    Agent {
        folder: PathBuf,
        fallback: ChildChoice,
        file: Weak<StoredSession>,
    },
}

impl Local {
    pub(super) fn new(starter: Option<LocalStarter>, engine: &Engine) -> Self {
        let record = match engine {
            Engine::Rho(runtime) => Record::Rho(runtime.choice_editor()),
            Engine::Acp(turns) => Record::Agent {
                folder: turns.choice_folder().to_owned(),
                fallback: ChildChoice::saved_in(turns.file())
                    .unwrap_or(ChildChoice::Own(StartedSessions::Unreadable(None))),
                file: Arc::downgrade(turns.file()),
            },
        };
        Self { starter, record }
    }

    fn starter(&self) -> Option<&SessionId> {
        self.starter.as_ref().map(LocalStarter::id)
    }

    fn read(&self) -> ChildChoice {
        match &self.record {
            Record::Rho(editor) => editor.read(),
            Record::Agent {
                folder, fallback, ..
            } => match SavedChoice::in_folder(folder) {
                Ok(Some(saved)) => ChildChoice::from_saved(saved),
                Ok(None) => fallback.clone(),
                Err(_) => ChildChoice::Own(StartedSessions::Unreadable(None)),
            },
        }
    }

    /// Creates the session's file, if it is to have one and has none yet.
    pub(super) fn ensure_file(&self) -> anyhow::Result<()> {
        match &self.record {
            Record::Rho(editor) => editor.ensure_file(),
            // An agent's session has one from the start.
            Record::Agent { .. } => Ok(()),
        }
    }

    fn save(&self, next: ChildChoice, write: ChoiceWrite) -> anyhow::Result<()> {
        match &self.record {
            Record::Rho(editor) => editor.save(next, write),
            Record::Agent { folder, file, .. } => {
                // Pin only the writer lease during a refresh. A background
                // copy is neither a client visit nor a queued mode change.
                let _lease = file.upgrade().context("session unloaded")?;
                started::save(folder, &next)
            }
        }
    }
}

#[derive(Clone)]
struct Resolved {
    source: SessionId,
    value: StartedSessions,
}

impl Resolved {
    fn admit_mode(
        &self,
        opened: &wire::PermissionModeOptions,
        configured: anyhow::Result<PermissionMode>,
        cap: Option<ModeCap>,
    ) -> anyhow::Result<()> {
        let current = match &self.readable()?.permission_mode {
            Some(StartedMode::Known(mode)) => *mode,
            Some(StartedMode::Unknown(_)) => unreachable!("checked by readable"),
            None => configured?,
        };
        // Predict exactly the mode hold_to_cap will allow, including a
        // runtime that offers only a stricter mode below the grant's cap.
        let admitted = match cap {
            Some(cap) => mode_cap::within_cap(opened.current, &opened.available, cap)
                .map_err(|_| anyhow::anyhow!("no permission mode within the grant"))?
                .unwrap_or(opened.current),
            None => opened.current,
        };
        anyhow::ensure!(
            PermissionMode::try_from(admitted).is_ok_and(|mode| ModeCap(current).allows(mode)),
            "the starter's permission mode changed while the session opened; start it again"
        );
        Ok(())
    }

    fn readable(
        &self,
    ) -> anyhow::Result<&rho_sessions::app::session_runtime::StartedSessionDefaults> {
        match &self.value {
            StartedSessions::Chosen(value) => {
                if let Some(StartedMode::Unknown(name)) = &value.permission_mode {
                    anyhow::bail!(
                        "session {} chose an unknown permission mode: {name}",
                        self.source
                    );
                }
                Ok(value)
            }
            StartedSessions::Unreadable(_) => {
                anyhow::bail!("session {}: {}", self.source, super::new::UNREADABLE_CHOICE)
            }
        }
    }
}

fn saved_choice(cwd: &Path, id: &SessionId) -> anyhow::Result<ChildChoice> {
    Ok(ChildChoice::from_saved(SavedChoice::by_id(
        cwd,
        id.as_str(),
    )?))
}

fn saved_starter(cwd: &Path, id: &SessionId) -> anyhow::Result<Option<SessionId>> {
    Ok(StoredSession::started_by_id(cwd, id.as_str())?
        .as_deref()
        .map(SessionId::from_string)
        .transpose()?)
}

impl Sessions {
    fn choice_record(
        &self,
        id: &SessionId,
        saved_in: Option<PathBuf>,
    ) -> anyhow::Result<Option<(ChildChoice, Option<SessionId>)>> {
        let loaded = self.loaded().get(id).cloned();
        if let Some(session) = loaded {
            return Ok(Some((
                session.choice.read(),
                session.choice.starter().cloned(),
            )));
        }
        let cwd = match saved_in {
            Some(cwd) => cwd,
            None => match StoredSession::workspace_of(id.as_str())? {
                Some(cwd) => cwd,
                None => return Ok(None),
            },
        };
        Ok(Some((saved_choice(&cwd, id)?, saved_starter(&cwd, id)?)))
    }

    fn resolve(
        &self,
        mut id: SessionId,
        mut cwd: Option<PathBuf>,
    ) -> anyhow::Result<Option<Resolved>> {
        let mut seen = HashSet::new();
        let mut fallback = None;
        loop {
            anyhow::ensure!(seen.insert(id.clone()), "loop in session starters at {id}");
            let Some((record, starter)) = self
                .choice_record(&id, cwd.take())
                .with_context(|| format!("could not read child settings of session {id}"))?
            else {
                return Ok(fallback);
            };
            let next = Resolved {
                source: id,
                value: record.local(),
            };
            match starter {
                Some(parent) if !matches!(record, ChildChoice::Own(_)) => {
                    fallback = Some(next);
                    id = parent;
                }
                _ => return Ok(Some(next)),
            }
        }
    }

    pub(super) async fn resolve_start(
        &self,
        id: &SessionId,
        cwd: Option<PathBuf>,
    ) -> Result<Option<wire::StartedSessionDefaults>, RpcError> {
        let _change = self.choices.changes.lock().await;
        let sessions = self.myself.upgrade().expect("daemon sessions");
        let id = id.clone();
        store_blocking("read the starter's choice", move || {
            let Some(choice) = sessions.resolve(id, cwd)? else {
                return Ok(None);
            };
            choice.readable()?;
            Ok(Some(options::started_session_defaults(&choice.value)))
        })
        .await
        .map_err(|e| RpcError::new(ErrorCode::SessionOpenFailed, e.message))
    }

    pub(super) async fn fork_choice(&self, id: SessionId) -> Result<ChildChoice, RpcError> {
        let _change = self.choices.changes.lock().await;
        let sessions = self.myself.upgrade().expect("daemon sessions");
        store_blocking("read child settings for the fork", move || {
            let choice = sessions
                .resolve(id, /*cwd*/ None)?
                .context("session disappeared")?;
            Ok(ChildChoice::Own(choice.value))
        })
        .await
    }

    /// Has the sessions `id` starts open on `to` once a switch moves it
    /// there from rho's loop, as its own choice in `folder`. Only a session
    /// on `to` reads that folder: until the handoff is saved, a restart
    /// reopens the session on rho's loop with the choice its file keeps. A
    /// runtime or model a person chose for them stays; a choice of rho's
    /// loop without a model reads as none.
    pub(super) async fn move_choice_from_rho(
        &self,
        id: &SessionId,
        to: AgentRuntime,
        folder: PathBuf,
    ) -> Result<(), RpcError> {
        let _change = self.choices.changes.lock().await;
        let sessions = self.myself.upgrade().expect("daemon sessions");
        let id = id.clone();
        store_blocking("move child settings", move || {
            let Some(Resolved { value, .. }) = sessions.resolve(id, /*cwd*/ None)? else {
                return Ok(());
            };
            match &value {
                StartedSessions::Chosen(chosen)
                    if chosen.runtime == AgentRuntime::Rho && chosen.model.is_none() => {}
                // One that does not read is left as it is.
                StartedSessions::Chosen(_) | StartedSessions::Unreadable(_) => return Ok(()),
            }
            let next = value.with_runtime(to, /*model*/ None)?;
            started::save(&folder, &ChildChoice::Own(next))
        })
        .await
    }

    /// What the sessions `session` starts open with once a switch moves it
    /// from the runtime that runs it now to rho's loop, for its handoff to
    /// record; [`Self::move_choice_from_rho`]'s rule, the other way. Call
    /// with the `changes` lock held until it is recorded.
    pub(super) async fn choice_on_rho(
        &self,
        session: &LoadedSession,
    ) -> Result<ChildChoice, RpcError> {
        let sessions = self.myself.upgrade().expect("daemon sessions");
        let (id, local, from) = (
            session.id.clone(),
            Arc::clone(&session.choice),
            session.runtime,
        );
        store_blocking("move child settings", move || {
            let kept = local.read();
            let Some(Resolved { value, .. }) = sessions.resolve(id, /*cwd*/ None)? else {
                return Ok(kept);
            };
            Ok(match &value {
                StartedSessions::Chosen(chosen)
                    if chosen.runtime == from && chosen.model.is_none() =>
                {
                    ChildChoice::Own(value.with_runtime(AgentRuntime::Rho, /*model*/ None)?)
                }
                StartedSessions::Chosen(_) | StartedSessions::Unreadable(_) => kept,
            })
        })
        .await
    }

    pub(super) async fn seed_choice(
        &self,
        session: &LoadedSession,
        cap: Option<ModeCap>,
    ) -> Result<(), RpcError> {
        let local = Arc::clone(&session.choice);
        let inherited = if matches!(local.starter, Some(LocalStarter::New(_))) {
            // Clearing a choice can expose a config edited during checkout.
            let configured = self
                .settings
                .config_to_open()
                .await
                .map(|config| config.permission_mode)
                .map_err(anyhow::Error::from);
            Some((session.feed.options().permission_mode, configured))
        } else {
            None
        };
        let sessions = self.myself.upgrade().expect("daemon sessions");
        let projection = store_blocking("read child settings", move || {
            let mut projection = Projection::new(&sessions);
            // Even a CLI delete can race admission. Only a reopened session
            // can have a settled fallback. Check the same cached parent
            // that seeds the follower, not a separate existence lookup.
            if let Some(LocalStarter::New(id) | LocalStarter::Explicit(id)) = &local.starter {
                let parent = projection.parent(id)?.with_context(|| {
                    format!("starter {id} disappeared while opening the session")
                })?;
                if let Some((mode, configured)) = inherited {
                    parent.admit_mode(&mode, configured, cap)?;
                } else {
                    parent.readable()?;
                }
            }
            let (view, refresh) = projection.view(local.read(), local.starter());
            if let Some(next) = refresh {
                local
                    .save(next, ChoiceWrite::Refresh)
                    .context("could not keep the starter's choice")?;
            }
            Ok(view)
        })
        .await
        .map_err(|e| RpcError::new(ErrorCode::SessionOpenFailed, e.message))?;
        session.feed.seed_choices(projection);
        Ok(())
    }

    /// Seeds the feed of a session opened only to be read, whose own choice
    /// is `own`. A delete may remove the starter meanwhile when the copy on
    /// disk is already current; `own` then shows without a source.
    pub(super) async fn seed_opened_to_read(
        &self,
        feed: &super::feed::Feed,
        own: ChildChoice,
        starter: Option<SessionId>,
    ) -> Result<(), RpcError> {
        let parent = self.starters_choice(starter).await?;
        feed.seed_choices(Projection::view_of(own, parent).0);
        Ok(())
    }

    /// Seeds the feed of session `id`, saved in `cwd`, which nothing has
    /// open. Its own choice is read last: a delete saves the last copy
    /// before it removes the starter, so a missing starter's is there.
    pub(super) async fn seed_unopened(
        &self,
        id: &SessionId,
        cwd: &Path,
        feed: &super::feed::Feed,
    ) -> Result<(), RpcError> {
        let (session, workspace) = (id.clone(), cwd.to_owned());
        let starter = store_blocking("read the session's starter", move || {
            Ok(saved_starter(&workspace, &session))
        })
        .await?;
        let parent = match &starter {
            Ok(starter) => self.starters_choice(starter.clone()).await?,
            Err(_) => None,
        };
        let (session, workspace) = (id.clone(), cwd.to_owned());
        let own = store_blocking("read child settings", move || {
            Ok(starter.and_then(|_| saved_choice(&workspace, &session)))
        })
        .await?;
        let (own, parent) = match own {
            Ok(own) => (own, parent),
            Err(error) => {
                // A damaged choice must not hide the conversation.
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::choices", %id, %error, "could not replay child settings");
                (ChildChoice::Own(StartedSessions::Unreadable(None)), None)
            }
        };
        feed.seed_choices(Projection::view_of(own, parent).0);
        Ok(())
    }

    /// What `starter` chose. Only this part of a read waits for the lock,
    /// which keeps a delete from removing one of its starters meanwhile.
    async fn starters_choice(&self, starter: Option<SessionId>) -> Result<Option<Found>, RpcError> {
        let Some(id) = starter else {
            return Ok(None);
        };
        let _change = self.choices.changes.lock().await;
        let sessions = self.myself.upgrade().expect("daemon sessions");
        store_blocking("read child settings", move || {
            Ok(Some(sessions.resolve(id, /*cwd*/ None)))
        })
        .await
    }

    fn publish_choices(&self) {
        let loaded: Vec<_> = self.loaded().values().cloned().collect();
        let mut projection = Projection::new(self);
        for session in loaded {
            let local = &session.choice;
            let ((value, source), refresh) = projection.view(local.read(), local.starter());
            if let Some(next) = refresh {
                if let Err(error) = local.save(next, ChoiceWrite::Refresh) {
                    tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::choices", session = %session.id, %error, "could not refresh the child settings copy");
                }
            }
            session.feed.update_started_session_defaults(value, source);
        }
    }

    /// Its caller holds [`Transactions::changes`], as an edit does.
    pub(super) async fn republish_choices(&self) -> Result<(), RpcError> {
        let sessions = self.myself.upgrade().expect("daemon sessions");
        store_blocking("refresh child settings", move || {
            sessions.publish_choices();
            Ok(())
        })
        .await
    }
}

/// One view per publication pass. Siblings share the same resolved source,
/// even when their starter is closed and has to be read from disk.
struct Projection<'a> {
    sessions: &'a Sessions,
    parents: HashMap<SessionId, Option<Resolved>>,
}

/// A starter's choice, `None` once the starter is gone.
type Found = anyhow::Result<Option<Resolved>>;

type View = (wire::StartedSessionDefaults, wire::StartedSessionsSource);

impl<'a> Projection<'a> {
    fn new(sessions: &'a Sessions) -> Self {
        Self {
            sessions,
            parents: HashMap::new(),
        }
    }

    fn parent(&mut self, id: &SessionId) -> Found {
        if let Some(parent) = self.parents.get(id) {
            return Ok(parent.clone());
        }
        let found = self.sessions.resolve(id.clone(), /*cwd*/ None)?;
        self.parents.insert(id.clone(), found.clone());
        Ok(found)
    }

    fn view(
        &mut self,
        local: ChildChoice,
        starter: Option<&SessionId>,
    ) -> (View, Option<ChildChoice>) {
        Self::view_of(local, starter.map(|id| self.parent(id)))
    }

    fn view_of(local: ChildChoice, parent: Option<Found>) -> (View, Option<ChildChoice>) {
        let own = matches!(local, ChildChoice::Own(_));
        let (value, source, refresh) = match parent {
            Some(Ok(Some(parent))) => {
                let next = if own {
                    None
                } else {
                    parent.readable().ok().cloned().map(ChildChoice::Following)
                };
                (
                    if own { local.local() } else { parent.value },
                    Some(session_to_wire(parent.source)),
                    next,
                )
            }
            Some(Ok(None)) if !own => (local.local(), None, Some(ChildChoice::Own(local.local()))),
            Some(Err(error)) if !own => {
                tracing::warn!(target: "rho_coding_agent::app::daemon_host::sessions::choices", %error,"could not resolve child settings");
                (StartedSessions::Unreadable(None), None, None)
            }
            _ => (local.local(), None, None),
        };
        let overridden = own && source.is_some();
        let view = (
            options::started_session_defaults(&value),
            wire::StartedSessionsSource::new(source, overridden),
        );
        (view, refresh.filter(|next| *next != local))
    }
}
