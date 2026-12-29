//! A machine's bot addresses. Each record commits independently; a named
//! record (even a tombstone) means old, unqualified callers must never choose.

use rho_gateways::discord::ids::ApplicationId;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{atomic::Ordering, Arc, Mutex, MutexGuard, PoisonError, Weak},
};

use rho_protocol::{BotFace, SecretValue, SessionId};
use tokio::sync::watch;
use uuid::Uuid;

use super::{
    record::{self, Identity, Record},
    service::{Bots, Refused},
};
use crate::paths::BotRoot;

#[derive(Clone)]
pub(crate) struct BotRegistry {
    legacy: Bots,
    directory: Arc<Directory>,
    unreadable: Option<Refused>,
}

#[derive(Default)]
pub(super) struct Directory {
    members: Mutex<Members>,
    changed: watch::Sender<()>,
    /// First sign-in needs an empty machine. Other creations can run together.
    pub(super) creating: tokio::sync::RwLock<()>,
}

/// Never take a bot lock or do I/O while holding this lock.
#[derive(Default)]
struct Members {
    named: BTreeMap<Uuid, Bots>,
    ever_named: bool,
    applications: BTreeMap<ApplicationId, Uuid>,
    starting: std::collections::BTreeSet<String>,
}

impl Directory {
    fn members(&self) -> MutexGuard<'_, Members> {
        self.members.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn notify(&self) {
        self.changed.send_replace(());
    }
}

impl BotRegistry {
    pub(crate) fn new(legacy: Bots) -> Self {
        let mut registry = Self {
            legacy,
            directory: Arc::default(),
            unreadable: None,
        };
        if let Err(error) = registry.restore() {
            tracing::error!(%error, "bots stay offline until their records are repaired and Rho restarts");
            registry.unreadable = Some(error);
        }
        registry
    }

    fn restore(&self) -> Result<(), Refused> {
        self.legacy.readable()?;
        let mut sessions = std::collections::BTreeSet::new();
        let mut check = |record: &Record| {
            for session in record::claimed_sessions(record) {
                if !sessions.insert(session) {
                    return Err(Refused::Unreadable(
                        "two bots claim the same conversation".to_owned(),
                    ));
                }
            }
            Ok(())
        };
        check(&self.legacy.state().record)?;
        self.register(&self.legacy)?;
        let dir = self.state_dir();
        let unreadable =
            |error| Refused::Unreadable(format!("could not read bot records: {error}"));
        for id in record::named(dir).map_err(unreadable)? {
            let mut identity = Identity::new(dir, BotRoot::Named(id));
            let record = identity.read().map_err(unreadable)?;
            if self.legacy.id() == id {
                return Err(Refused::Unreadable("duplicate bot ID".to_owned()));
            }
            check(&record)?;
            self.register(&self.legacy.named(identity, record))?;
        }
        Ok(())
    }

    /// `lead` replies to the message `id` that a bot had sent it. The error is
    /// for its model.
    pub(crate) fn lead_replied(
        &self,
        lead: &SessionId,
        id: &str,
        reply: &str,
    ) -> Result<(), String> {
        for bot in self.all() {
            match bot.lead_replied(lead, id, reply) {
                Ok(true) => return Ok(()),
                Err(why @ Refused::NotSaved(_)) => {
                    tracing::warn!(%why, "could not save a lead's reply");
                    return Err("The reply could not be saved, so nothing was sent.".to_owned());
                }
                Ok(false) | Err(_) => {}
            }
        }
        Err("This request is closed: it had its reply, newer ones took its place, or the channel, its people or its lead changed. Nothing was sent.".to_owned())
    }

    fn state_dir(&self) -> &Path {
        self.legacy
            .0
            .identity
            .file
            .parent()
            .expect("bot record has a directory")
    }

    fn register(&self, bot: &Bots) -> Result<(), Refused> {
        bot.0
            .directory
            .set(Arc::downgrade(&self.directory))
            .map_err(|_| Refused::Unreadable("bot already registered".to_owned()))?;
        let state = bot.state();
        let application = state
            .record
            .discord()
            .ok()
            .map(|discord| discord.application)
            .or_else(|| state.record.removal.as_ref()?.application);
        let mut members = self.directory.members();
        if let Some(app) = application {
            if members.applications.insert(app, bot.id()).is_some() {
                return Err(Refused::ApplicationInUse);
            }
        }
        if let BotRoot::Named(id) = bot.root() {
            members.ever_named = true;
            if !bot.retired() {
                members.named.insert(id, bot.clone());
            }
        }
        Ok(())
    }

    fn readable(&self) -> Result<(), Refused> {
        match &self.unreadable {
            Some(error) => Err(error.clone()),
            None => Ok(()),
        }
    }

    pub(crate) fn legacy(&self) -> &Bots {
        &self.legacy
    }

    pub(crate) fn single(&self) -> Result<&Bots, Refused> {
        self.readable()?;
        if self.legacy.retired() || self.directory.members().ever_named {
            return Err(Refused::ChooseBot);
        }
        Ok(&self.legacy)
    }

    pub(crate) fn all(&self) -> Vec<Bots> {
        if self.unreadable.is_some() {
            return Vec::new();
        }
        let members = self.directory.members();
        std::iter::once(self.legacy.clone())
            .filter(|bot| !bot.retired())
            .chain(members.named.values().cloned())
            .collect()
    }

    pub(crate) fn get(&self, id: Uuid) -> Result<Bots, Refused> {
        self.readable()?;
        let bot = if id == self.legacy.id() {
            self.legacy.clone()
        } else {
            self.directory
                .members()
                .named
                .get(&id)
                .cloned()
                .ok_or(Refused::UnknownBot)?
        };
        if bot.state().record == Record::default() {
            return Err(Refused::UnknownBot);
        }
        Ok(bot)
    }

    pub(crate) fn by_root(&self, root: BotRoot) -> Result<Bots, Refused> {
        let id = match root {
            // A saved conversation can outlive a lost legacy record. It
            // keeps its bot restrictions, but is not any bot's current seat.
            BotRoot::Legacy if !self.legacy.retired() => {
                self.readable()?;
                return Ok(self.legacy.clone());
            }
            BotRoot::Legacy => self.legacy.id(),
            BotRoot::Named(id) => id,
        };
        let bot = self.get(id)?;
        if bot.root() != root {
            return Err(Refused::UnknownBot);
        }
        Ok(bot)
    }

    pub(crate) fn create(
        &self,
        name: &str,
        face: BotFace,
        additional: bool,
    ) -> Result<Bots, Refused> {
        self.readable()?;
        let _creating = self
            .directory
            .creating
            .try_read()
            .map_err(|_| Refused::Creating)?;
        if !additional {
            self.single()?.add(name, face)?;
            return Ok(self.legacy.clone());
        }
        if !self.directory.members().ever_named && !self.legacy.retired() {
            match self.legacy.add(name, face) {
                Ok(_) => return Ok(self.legacy.clone()),
                Err(Refused::AnotherBot(_) | Refused::Removing(_) | Refused::UnknownBot) => {}
                Err(error) => return Err(error),
            }
        }
        let bot = self.fresh();
        bot.add(name, face)?;
        self.register(&bot)?;
        self.directory.notify();
        Ok(bot)
    }

    fn fresh(&self) -> Bots {
        let identity = Identity::new(self.state_dir(), BotRoot::Named(Uuid::new_v4()));
        self.legacy.named(identity, Record::default())
    }

    pub(crate) async fn create_discord(&self, token: &SecretValue) -> Result<Bots, Refused> {
        self.readable()?;
        let _creating = self
            .directory
            .creating
            .try_write()
            .map_err(|_| Refused::Creating)?;
        if !self.directory.members().named.is_empty() {
            return Err(Refused::ChooseBot);
        }
        {
            let state = self.legacy.state();
            state.record.refuse_while_removing(&state.live)?;
            if let Some(bot) = &state.record.bot {
                return Err(Refused::AnotherBot(bot.name.clone()));
            }
        }
        let fresh = self.legacy.retired() || self.directory.members().ever_named;
        let bot = if fresh {
            self.fresh()
        } else {
            self.legacy.clone()
        };
        bot.sign_in(token, /*creating*/ true, || {
            if fresh {
                self.register(&bot)?;
                self.directory.notify();
            }
            Ok(())
        })
        .await?;
        Ok(bot)
    }

    pub(crate) fn claims_session(&self, session: &str) -> bool {
        self.all().iter().any(|bot| {
            record::claimed_sessions(&bot.state().record).any(|claimed| claimed == session)
        })
    }

    /// Two linked machines can hand back the same session id. Keep that
    /// id claimed from the final ownership check through the durable save.
    pub(crate) fn start_work<T>(
        &self,
        session: &str,
        save: impl FnOnce() -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        self.readable()?;
        if !self.directory.members().starting.insert(session.to_owned()) {
            return Err(Refused::OtherWork);
        }
        let result = if self.claims_session(session) {
            Err(Refused::OtherWork)
        } else {
            save()
        };
        self.directory.members().starting.remove(session);
        result
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<()> {
        self.directory.changed.subscribe()
    }
}

impl Bots {
    pub(crate) fn id(&self) -> Uuid {
        self.0.identity.id
    }

    pub(crate) fn root(&self) -> BotRoot {
        self.0.identity.root
    }

    pub(super) fn directory(&self) -> Option<Arc<Directory>> {
        self.0.directory.get().and_then(Weak::upgrade)
    }

    pub(super) fn retired(&self) -> bool {
        self.0.identity.retired.load(Ordering::Acquire)
    }

    pub(super) fn retire(&self) {
        self.0.identity.retired.store(true, Ordering::Release);
        if let Some(directory) = self.directory() {
            directory.members().named.remove(&self.id());
            directory.notify();
        }
    }

    /// Reserve only this application across Discord and credential-store I/O.
    /// A cancelled first sign-in releases it; a token rotation keeps it.
    pub(super) fn claim(&self, app: ApplicationId) -> Result<Claim, Refused> {
        let mut claim = Claim {
            directory: None,
            app,
        };
        if let Some(directory) = self.directory() {
            let mut members = directory.members();
            match members.applications.get(&app) {
                Some(id) if *id != self.id() => return Err(Refused::ApplicationInUse),
                Some(_) => {}
                None => {
                    members.applications.insert(app, self.id());
                    claim.directory = Some(directory.clone());
                }
            }
        }
        Ok(claim)
    }

    pub(super) fn release(&self, app: ApplicationId) {
        if let Some(directory) = self.directory() {
            directory.members().applications.remove(&app);
        }
    }
}

pub(super) struct Claim {
    directory: Option<Arc<Directory>>,
    app: ApplicationId,
}

impl Claim {
    pub(super) fn keep(mut self) {
        self.directory = None;
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(directory) = &self.directory {
            directory.members().applications.remove(&self.app);
        }
    }
}

#[cfg(test)]
#[path = "registry_tests.rs"]
mod tests;
