//! What linked machines are offered, and what is taken from them. The mesh
//! supplies the authenticated sender, never a claim from the message.

use std::sync::{MutexGuard, PoisonError};

use super::{super::mesh, apply::Source, *};
use crate::app::mesh::store::NotLinked;
use rho_daemon_link::machines_client::full_grant;

/// Leaves only the machines the links, as they are now, say yes to.
pub(super) type AskLinks = fn(BTreeSet<DaemonId>) -> Result<BTreeSet<DaemonId>, RpcError>;

/// Those this machine is linked with.
pub(super) fn linked(mut machines: BTreeSet<DaemonId>) -> Result<BTreeSet<DaemonId>, RpcError> {
    let links = mesh::load_links()?;
    machines.retain(|id| links.find(id.as_str()).is_ok());
    Ok(machines)
}

/// Those this machine lets do all a new link may.
pub(super) fn authorize(mut machines: BTreeSet<DaemonId>) -> Result<BTreeSet<DaemonId>, RpcError> {
    let links = mesh::load_links()?;
    machines.retain(|id| {
        links
            .find(id.as_str())
            .is_ok_and(|link| full_grant(&link.may_here).is_ok())
    });
    Ok(machines)
}

/// What came of [`SharedStore::exchange`].
#[derive(Debug, PartialEq)]
pub(in crate::app) struct Exchanged {
    /// What the sender lacks.
    pub(in crate::app) answer: SharedExchange,
    /// How many of its changes and stops this machine's rules refused.
    /// Bringing one again changes nothing until a grant here does.
    pub(in crate::app) refused: usize,
}

/// What a linked machine told this one of itself since they last connected.
#[derive(Default)]
pub(super) struct Told {
    /// Whether it shares, once it said.
    shares: Option<bool>,
    /// How many calls of its own this machine took.
    calls: u64,
}

/// Lists a machine as one whose rho can't share, until dropped
/// ([`SharedStore::outdated`]).
pub(in crate::app) struct Outdated<'a> {
    store: &'a SharedStore,
    machine: DaemonId,
}

impl Drop for Outdated<'_> {
    fn drop(&mut self) {
        let mut listed = self.store.outdated_connections();
        if let Some(at) = listed.iter().position(|id| *id == self.machine) {
            listed.swap_remove(at);
        }
        drop(listed);
        self.store.config.shared_changed.send_replace(());
    }
}

/// What this machine has for a linked one ([`SharedStore::offer_to`]).
pub(in crate::app) struct Offer {
    pub(in crate::app) brings: SharedExchange,
    /// That machine, if it had said it shares.
    pub(in crate::app) to: Option<SharedWriter>,
    pub(in crate::app) heard: Heard,
}

/// Where things stood as a machine was made an offer.
#[derive(Clone, Debug)]
pub(in crate::app) struct Heard {
    /// How many calls of the machine's own were taken.
    calls: u64,
    /// This machine, if it shared.
    writer: Option<SharedWriter>,
}

/// How an exchange came over the link.
pub(in crate::app) enum Came {
    /// The machine called.
    AsCall,
    /// It answered the offer made with this. A call taken since the offer
    /// is newer, so that one decides whether the machine shares. Only an
    /// answer is sure to hold all its settings, as a machine may call
    /// before it knows that this one shares.
    AsAnswer(Heard),
}

/// The machines whose word is taken here, of those that one exchange and
/// the changes held here name.
struct Trusted<'a> {
    machines: BTreeSet<DaemonId>,
    this: &'a DaemonId,
    sender: &'a DaemonId,
}

impl Trusted<'_> {
    /// `through` with the sender added, if this machine trusts all of it.
    fn route(&self, through: &BTreeSet<DaemonId>) -> Option<BTreeSet<DaemonId>> {
        let mut route = through.clone();
        route.insert(self.sender.clone());
        self.all(&route).then_some(route)
    }

    /// Whether what is held of `item` came only by way of such machines.
    /// Otherwise it is not to be applied, which is no failure to do so.
    fn holds(&self, item: &Item) -> bool {
        (item.records.iter()).all(|record| self.all(&record.through))
    }

    fn all(&self, route: &BTreeSet<DaemonId>) -> bool {
        (route.iter()).all(|id| id == self.this || self.machines.contains(id))
    }
}

impl SharedStore {
    /// Forgets whether `machine` shares, as it may have stopped while the
    /// two were apart: it is offered no settings until it says so again.
    pub(in crate::app) async fn connected(&self, machine: &DaemonId) {
        let mut told = self.lock.lock().await;
        self.hear(
            told.entry(machine.clone()).or_default(),
            /*shares*/ None,
        );
    }

    /// Lists `machine` as one whose rho can't share, for as long as the
    /// connection that showed it holds what this returns. Another connection
    /// to it lists it by itself, as one may replace the other.
    pub(in crate::app) fn outdated(&self, machine: &DaemonId) -> Outdated<'_> {
        self.outdated_connections().push(machine.clone());
        self.config.shared_changed.send_replace(());
        Outdated {
            store: self,
            machine: machine.clone(),
        }
    }

    pub(super) fn outdated_now(&self) -> BTreeSet<DaemonId> {
        self.outdated_connections().iter().cloned().collect()
    }

    fn outdated_connections(&self) -> MutexGuard<'_, Vec<DaemonId>> {
        self.outdated.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes a machine's word on whether it shares, `None` to forget it.
    fn hear(&self, told: &mut Told, shares: Option<bool>) {
        let said_no = told.said_no();
        told.shares = shares;
        if said_no != told.said_no() {
            self.config.shared_changed.send_replace(());
        }
    }

    /// Drops what is noted of machines this one is not linked with.
    pub(in crate::app) async fn keep_linked(&self) -> Result<(), RpcError> {
        let _told = self.lock.lock().await;
        let mut state = self.load()?;
        let noted = state.peers.len();
        if noted == 0 {
            return Ok(());
        }
        let linked = ask(self.linked, state.peers.keys().cloned().collect()).await?;
        state.peers.retain(|id, _| linked.contains(id));
        if state.peers.len() != noted {
            self.save(&state)?;
        }
        Ok(())
    }

    /// Notes that `machine` is linked with this one no more.
    pub(in crate::app) async fn unlinked(&self, machine: &DaemonId) -> Result<(), RpcError> {
        let mut told = self.lock.lock().await;
        self.hear(
            told.entry(machine.clone()).or_default(),
            /*shares*/ None,
        );
        let mut state = self.load()?;
        if state.peers.remove(machine).is_some() {
            self.save(&state)?;
        }
        Ok(())
    }

    /// What to send `machine`: every change and stop held here, but no
    /// change to one that has not said it shares since the two connected.
    /// Its answer is to come [`Came::AsAnswer`].
    pub(in crate::app) async fn offer_to(&self, machine: &DaemonId) -> Result<Offer, RpcError> {
        let mut told = self.lock.lock().await;
        let told = told.entry(machine.clone()).or_default();
        let mut state = self.load()?;
        let peer = state.peers.remove(machine).filter(|_| told.shares());
        let brings = offer(state, told.shares());
        Ok(Offer {
            to: peer.map(|peer| peer.writer),
            heard: Heard {
                calls: told.calls,
                writer: brings.writer.clone(),
            },
            brings,
        })
    }

    /// Takes what `sender`'s own connection brought, as this machine's
    /// rules allow, and answers what `sender` lacks. Whether `sender`
    /// shares is noted whatever it may do here, so that a person can see it
    /// and stop it: that gives it no rights.
    ///
    /// Stops come first, those for other machines included, so nothing is
    /// applied by an exchange that stops this machine, and a machine that
    /// is stopped still passes the others' stops on. An error means that
    /// something could not be read or saved: bringing it all again changes
    /// nothing that was taken, and takes the rest.
    pub(in crate::app) async fn exchange(
        &self,
        sender: &DaemonId,
        came: Came,
        brought: SharedExchange,
    ) -> Result<Exchanged, RpcError> {
        let sharing = brought.writer.as_ref();
        if sharing.is_some_and(|w| w.machine != *sender || !is_generation(&w.generation)) {
            return Err(invalid("Invalid shared writer"));
        }
        let mut told = self.lock.lock().await;
        // Asked with the store locked, so that one unlinked since is not
        // noted again after `unlinked` dropped it.
        if ask(self.linked, [sender.clone()].into()).await?.is_empty() {
            return Err(mesh::not_linked(NotLinked(sender.to_string())));
        }
        let told = told.entry(sender.clone()).or_default();
        let late = match &came {
            Came::AsCall => {
                told.calls += 1;
                false
            }
            Came::AsAnswer(heard) => heard.calls != told.calls,
        };
        let mut state = self.load()?;
        if !late {
            self.hear(told, Some(sharing.is_some()));
            if state.note(sender, sharing) {
                self.save(&state)?;
            }
        }
        let held = (state.active.iter())
            .flat_map(|active| active.items.values())
            .flat_map(|item| &item.records);
        let named = (brought.records.iter().chain(held))
            .map(|record| &record.through)
            .chain(brought.stops.iter().map(|stop| &stop.through))
            .flatten()
            .chain([sender])
            .cloned()
            .collect();
        let trusted = Trusted {
            machines: ask(self.authorize, named).await?,
            this: &self.machine,
            sender,
        };
        let refused = if trusted.machines.contains(sender) {
            self.take(state, &trusted, &brought).await?
        } else {
            brought.records.len() + brought.stops.len()
        };
        let mut state = self.load()?;
        if let Came::AsAnswer(heard) = came {
            if state.note_received(sender, sharing, heard.writer.as_ref()) {
                self.save(&state)?;
            }
        }
        let mut answer = offer(state, told.shares());
        answer.records.retain(|ours| {
            let same = brought
                .records
                .iter()
                .find(|theirs| theirs.same_change(ours));
            same.is_none_or(|theirs| self.shortens(&theirs.through, &ours.through))
        });
        answer.stops.retain(|ours| {
            let same = brought
                .stops
                .iter()
                .find(|theirs| theirs.target == ours.target);
            same.is_none_or(|theirs| self.shortens(&theirs.through, &ours.through))
        });
        Ok(Exchanged { answer, refused })
    }

    /// Whether a machine that holds something by way of `theirs` would
    /// keep it by way of `ours` instead, once this machine passed it on.
    fn shortens(&self, theirs: &BTreeSet<DaemonId>, ours: &BTreeSet<DaemonId>) -> bool {
        let mut route = ours.clone();
        route.insert(self.machine.clone());
        shorter(&route, theirs)
    }

    /// Takes what a sender trusted by itself brought: how much was refused.
    async fn take(
        &self,
        mut state: State,
        trusted: &Trusted<'_>,
        brought: &SharedExchange,
    ) -> Result<usize, RpcError> {
        let mut refused = 0;
        let mut changed = false;
        for stop in &brought.stops {
            let route = trusted
                .route(&stop.through)
                .filter(|_| is_generation(&stop.target.generation));
            let Some(route) = route else {
                refused += 1;
                continue;
            };
            changed |= state.take_stop(&self.machine, &stop.target, route);
        }
        let Some(active) = &mut state.active else {
            if changed {
                self.save(&state)?;
            }
            return Ok(refused);
        };
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        for record in &brought.records {
            let Some(route) = trusted.route(&record.through) else {
                refused += 1;
                continue;
            };
            // Most of what comes is here already, as each brings all it has.
            let held = (active.items.get_mut(&record.item).into_iter())
                .flat_map(|item| &mut item.records)
                .find(|held| held.same_change(record));
            if let Some(held) = held {
                // One a machine limited since passed on goes by who else did.
                if shorter(&route, &held.through) || !trusted.all(&held.through) {
                    held.through = route;
                    changed = true;
                }
                continue;
            }
            let mut record = record.clone();
            record.through = route;
            groups.entry(record.item.clone()).or_default().push(record);
        }
        // What waits here is looked at again whoever calls, as a sender does
        // not bring what it knows this machine to hold.
        for (key, item) in &active.items {
            if item.waits_here() && trusted.holds(item) {
                groups.entry(key.clone()).or_default();
            }
        }
        if changed {
            self.save(&state)?;
        }
        // No side of a conflict may reach the file before the other
        // changes to the same item in this exchange have been merged.
        let mut failed = None;
        for (key, group) in groups {
            let count = group.len();
            match self.take_item(trusted, &key, group).await {
                Ok(()) => {}
                // Each later item would wait for the same file, with the
                // store locked. The sender brings them all again.
                Err(ReadError::StillSaving(error)) => return Err(error),
                Err(ReadError::Other(error))
                    if error.error_code() == Some(ErrorCode::InvalidParams) =>
                {
                    refused += count;
                }
                Err(ReadError::Other(error)) => {
                    failed.get_or_insert(error);
                }
            }
        }
        failed.map_or(Ok(refused), Err)
    }

    /// Takes `records`, all changes to `key`, then tries to apply the one
    /// held if it waits: what was brought may all be refused, or older.
    async fn take_item(
        &self,
        trusted: &Trusted<'_>,
        key: &SettingKey,
        records: Vec<SharedRecord>,
    ) -> Result<(), ReadError> {
        let taken = match records.is_empty() {
            true => Ok(()),
            false => self.take_records(key, records).await,
        };
        if matches!(taken, Err(ReadError::StillSaving(_))) {
            return taken;
        }
        let state = self.load()?;
        let item = state.active.as_ref().and_then(|a| a.items.get(key));
        if item.is_some_and(|item| item.waits_here() && trusted.holds(item)) {
            let (state, snapshot) = self.read().await?;
            if self.reconsider(state, snapshot, key.clone()).await? {
                return Err(RpcError::new(
                    ErrorCode::InternalError,
                    format!("could not write {} to config.toml", key.as_str()),
                )
                .into());
            }
        }
        taken
    }

    async fn take_records(
        &self,
        key: &SettingKey,
        records: Vec<SharedRecord>,
    ) -> Result<(), ReadError> {
        // Read before the route is checked, as finding the links can read
        // config.toml too, and would wait for a save of it without telling so.
        let (state, snapshot) = self.read().await?;
        // A person here may have limited a machine since the last item.
        let through = (records.iter().flat_map(|record| &record.through))
            .cloned()
            .collect();
        self.check_route(&through).await?;
        self.accept(state, snapshot, key.clone(), records, Source::Link)
            .await?;
        Ok(())
    }

    pub(super) async fn check_route(&self, through: &BTreeSet<DaemonId>) -> Result<(), RpcError> {
        let mut route = through.clone();
        route.remove(&self.machine);
        if ask(self.authorize, route.clone()).await? != route {
            return Err(invalid(
                "An unlinked or restricted machine passed on this change",
            ));
        }
        Ok(())
    }
}

/// Asks the links `about` machines, which can block.
async fn ask(
    about: AskLinks,
    machines: BTreeSet<DaemonId>,
) -> Result<BTreeSet<DaemonId>, RpcError> {
    auth::off_workers(move || about(machines)).await?
}

/// Whether it is one a machine makes as it starts to share. A machine this
/// one limits names its own too, and that is saved and shown here, so it is
/// not to be just any text.
fn is_generation(text: &str) -> bool {
    Uuid::try_parse(text).is_ok_and(|id| id.to_string() == text)
}

impl Told {
    fn shares(&self) -> bool {
        self.shares == Some(true)
    }

    /// Whether it said that it does not share.
    pub(super) fn said_no(&self) -> bool {
        self.shares == Some(false)
    }
}

impl Item {
    /// Whether its change may be applied now without a person deciding: a
    /// write that did not finish, a sign-in, a newer rho, or a file read in
    /// the middle of an edit, which looked like this machine's own value.
    /// Not one whose write displaced an edit a person is to put back.
    fn waits_here(&self) -> bool {
        let hidden = || match (&self.applied, self.candidate()) {
            (Some(applied), Some(shared)) => !applied.pinned && applied.value != shared.value,
            _ => false,
        };
        !self.blocked()
            && (self.unfinished || self.pending.is_some() || self.intent.is_some() || hidden())
    }
}

impl State {
    /// Notes that `sender` shares as `sharing`, or not at all: whether that
    /// is new.
    fn note(&mut self, sender: &DaemonId, sharing: Option<&SharedWriter>) -> bool {
        let Some(writer) = sharing else {
            return self.peers.remove(sender).is_some();
        };
        if (self.peers.get(sender)).is_some_and(|peer| peer.writer == *writer) {
            return false;
        }
        let peer = SharedMachine::new(writer.clone(), /*received*/ false);
        self.peers.insert(sender.clone(), peer);
        true
    }

    /// Notes that the settings of `sender` arrived, which answered as
    /// `theirs` an offer this machine made as `ours`: whether that is new.
    /// Not if either has stopped or started again since.
    fn note_received(
        &mut self,
        sender: &DaemonId,
        theirs: Option<&SharedWriter>,
        ours: Option<&SharedWriter>,
    ) -> bool {
        let Some(peer) = self.peers.get_mut(sender) else {
            return false;
        };
        let now = self.active.as_ref().map(|active| &active.writer);
        let both = ours.is_some() && ours == now && theirs == Some(&peer.writer);
        both && !std::mem::replace(&mut peer.received, true)
    }

    /// Takes the stop of `target`, which came by way of `route`, on
    /// machine `this`: whether that changed anything.
    fn take_stop(
        &mut self,
        this: &DaemonId,
        target: &SharedWriter,
        route: BTreeSet<DaemonId>,
    ) -> bool {
        if target.machine == *this {
            // One for an earlier start here is over.
            return self.active.take_if(|a| a.writer == *target).is_some();
        }
        if let Some(held) = self.stops.iter_mut().find(|stop| stop.target == *target) {
            let better = shorter(&route, &held.through);
            if better {
                held.through = route;
            }
            return better;
        }
        let mut stop = SharedStopRequest::new(target.clone());
        stop.through = route;
        self.stops.push(stop);
        true
    }
}

/// What `state` holds for a machine that shares, or for one that does not.
fn offer(state: State, shares: bool) -> SharedExchange {
    let mut offer = SharedExchange::default();
    offer.stops = state.stops;
    if let Some(active) = state.active {
        offer.writer = Some(active.writer);
        if shares {
            offer.records = active
                .items
                .into_values()
                .flat_map(|item| item.records)
                .collect();
        }
    }
    offer
}

/// Whether `route` leaves out a machine `held` names and adds none.
fn shorter(route: &BTreeSet<DaemonId>, held: &BTreeSet<DaemonId>) -> bool {
    route.len() < held.len() && route.is_subset(held)
}

#[cfg(test)]
#[path = "incoming_tests.rs"]
mod tests;
