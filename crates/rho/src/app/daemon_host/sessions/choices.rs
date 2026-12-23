//! A start snapshots the nearest local choice, not the feed. An edit
//! resolves, persists and publishes under the same lock. No transaction
//! waits for an engine or holds the loaded map across file I/O.

use std::{collections::HashSet, path::PathBuf};

use anyhow::Context;
use rho_protocol::{self as wire, ErrorCode, RpcError};
use rho_sdk::SessionId;
use tokio::sync::{Mutex, RwLock};

use super::{
    acp_turns::started, engine::Engine, options, store::store_blocking, LoadedSession, Sessions,
};
use crate::{
    app::{
        daemon_host::wire::session_to_wire,
        session_runtime::{ChildChoice, ChoiceEditor, StartedMode, StartedSessions},
    },
    session::{Session as StoredSession, SessionListing},
};

#[path = "choices_edit.rs"]
mod edit;

#[derive(Default)]
pub(super) struct Transactions {
    // A delete must see even the children between binding and registration.
    pub(super) opening: RwLock<()>,
    pub(super) changes: Mutex<()>,
}

pub(super) struct Local {
    starter: Option<SessionId>,
    record: Record,
}

enum Record {
    Rho(ChoiceEditor),
    Agent(PathBuf, ChildChoice),
}

impl Local {
    pub(super) fn new(starter: Option<SessionId>, engine: &Engine) -> Self {
        let record = match engine {
            Engine::Rho(runtime) => Record::Rho(runtime.choice_editor()),
            Engine::Acp(turns) => Record::Agent(
                turns.choice_folder().to_owned(),
                ChildChoice::saved_in(turns.file())
                    .unwrap_or_else(|_| ChildChoice::Own(StartedSessions::Unreadable(None))),
            ),
        };
        Self { starter, record }
    }

    fn read(&self) -> ChildChoice {
        match &self.record {
            Record::Rho(editor) => editor.read(),
            Record::Agent(dir, fallback) => {
                started::read_kept(dir).unwrap_or_else(|| fallback.clone())
            }
        }
    }

    fn save(&self, next: ChildChoice) -> anyhow::Result<()> {
        match &self.record {
            Record::Rho(editor) => editor.save(next),
            Record::Agent(dir, _) => started::save(dir, &next),
        }
    }
}

struct Resolved {
    source: SessionId,
    value: StartedSessions,
}

impl Resolved {
    fn readable(&self) -> anyhow::Result<&crate::app::session_runtime::StartedSessionDefaults> {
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
                session.choice.starter.clone(),
            )));
        }
        let cwd = match saved_in {
            Some(cwd) => cwd,
            None => match StoredSession::workspace_of(id.as_str())? {
                Some(cwd) => cwd,
                None => return Ok(None),
            },
        };
        let choice = started::saved_by_id(&cwd, id.as_str())?;
        let starter = StoredSession::started_by_id(&cwd, id.as_str())?
            .as_deref()
            .map(SessionId::from_string)
            .transpose()?;
        Ok(Some((choice, starter)))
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
    ) -> Result<wire::StartedSessionDefaults, RpcError> {
        let _change = self.choices.changes.lock().await;
        let sessions = self.myself.upgrade().expect("daemon sessions");
        let id = id.clone();
        store_blocking("read the starter's choice", move || {
            let Some(choice) = sessions.resolve(id, cwd)? else {
                return Ok(wire::StartedSessionDefaults::default());
            };
            choice.readable()?;
            Ok(options::started_session_defaults(&choice.value))
        })
        .await
        .map_err(|e| RpcError::new(ErrorCode::SessionOpenFailed, e.message))
    }

    pub(super) async fn fork_choice(&self, id: SessionId) -> Result<ChildChoice, RpcError> {
        let _change = self.choices.changes.lock().await;
        let sessions = self.myself.upgrade().expect("daemon sessions");
        store_blocking("read child settings for the fork", move || {
            let choice = sessions.resolve(id, None)?.context("session disappeared")?;
            Ok(ChildChoice::Own(choice.value))
        })
        .await
    }

    fn project(
        &self,
        local: ChildChoice,
        starter: Option<SessionId>,
    ) -> (wire::StartedSessionDefaults, wire::StartedSessionsSource) {
        let own = matches!(local, ChildChoice::Own(_));
        let source = starter.map(|id| self.resolve(id, None)).transpose();
        let (value, source) = match source {
            Ok(Some(Some(parent))) => (
                if own { local.local() } else { parent.value },
                Some(session_to_wire(parent.source)),
            ),
            Err(error) if !own => {
                tracing::warn!(%error,"could not resolve child settings");
                (StartedSessions::Unreadable(None), None)
            }
            _ => (local.local(), None),
        };
        let overridden = own && source.is_some();
        (
            options::started_session_defaults(&value),
            wire::StartedSessionsSource::new(source, overridden),
        )
    }

    pub(super) async fn seed_choice(&self, session: &LoadedSession) {
        let local = session.choice.read();
        let starter = session.choice.starter.clone();
        let sessions = self.myself.upgrade().expect("daemon sessions");
        let projection = tokio::task::spawn_blocking(move || sessions.project(local, starter))
            .await
            .expect("child settings lookup");
        session.feed.seed_choices(projection);
    }

    pub(super) async fn seed_unloaded(
        &self,
        id: &SessionId,
        feed: &super::feed::Feed,
    ) -> Result<(), RpcError> {
        let _change = self.choices.changes.lock().await;
        let sessions = self.myself.upgrade().expect("daemon sessions");
        let id = id.clone();
        let projection = store_blocking("read child settings", move || {
            let (local, starter) = sessions
                .choice_record(&id, None)?
                .context("session disappeared")?;
            Ok(sessions.project(local, starter))
        })
        .await?;
        feed.seed_choices(projection);
        Ok(())
    }

    fn publish_choices(&self) {
        let loaded: Vec<_> = self.loaded().values().cloned().collect();
        for session in loaded {
            let (value, source) =
                self.project(session.choice.read(), session.choice.starter.clone());
            session.feed.update_started_session_defaults(value, source);
        }
    }

    pub(super) async fn republish_choices(&self) -> Result<(), RpcError> {
        let sessions = self.myself.upgrade().expect("daemon sessions");
        store_blocking("refresh child settings", move || {
            sessions.publish_choices();
            Ok(())
        })
        .await
    }

    pub(super) async fn settle_children(&self, id: &SessionId) -> Result<(), RpcError> {
        let sessions = self.myself.upgrade().expect("daemon sessions");
        let id = id.clone();
        store_blocking(
            "keep child settings before deleting the starter",
            move || {
                let loaded: Vec<_> = sessions
                    .loaded()
                    .values()
                    .filter(|s| s.choice.starter.as_ref() == Some(&id))
                    .cloned()
                    .collect();
                let mut saved = StoredSession::list_all(SessionListing::Everything)?;
                saved.retain(|s| {
                    s.started_by.as_deref() == Some(id.as_str())
                        && !loaded.iter().any(|l| l.id.as_str() == s.id)
                });
                if loaded.is_empty() && saved.is_empty() {
                    return Ok(());
                }
                let choice = sessions
                    .resolve(id, None)?
                    .context("could not find starter")?;
                let own = ChildChoice::Own(choice.value);
                for session in loaded {
                    if !matches!(session.choice.read(), ChildChoice::Own(_)) {
                        session.choice.save(own.clone())?;
                    }
                }
                for child in saved {
                    if matches!(
                        started::saved_by_id(&child.cwd, &child.id)?,
                        ChildChoice::Own(_)
                    ) {
                        continue;
                    }
                    let (file, _) = StoredSession::open_exact_in_workspace(&child.cwd, &child.id)?
                        .context("child disappeared")?;
                    if let Some(dir) = started::artifacts(file.engine()?)? {
                        started::save(&dir, &own)?;
                    } else {
                        own.save(&file, None)?;
                    }
                }
                Ok(())
            },
        )
        .await
    }
}
