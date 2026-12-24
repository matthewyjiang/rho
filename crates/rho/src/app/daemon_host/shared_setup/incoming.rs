//! The mesh supplies the authenticated sender, never a claim from the record.

use std::collections::BTreeSet;

use super::{apply::Source, *};
use crate::app::mesh::vouch::full_grant;

pub(super) type Authorize = fn(BTreeSet<DaemonId>) -> Result<BTreeSet<DaemonId>, RpcError>;

pub(super) fn authorize(mut machines: BTreeSet<DaemonId>) -> Result<BTreeSet<DaemonId>, RpcError> {
    let links = super::super::mesh::load_links()?;
    machines.retain(|id| {
        links
            .find(id.as_str())
            .is_ok_and(|link| full_grant(&link.may_here).is_ok())
    });
    Ok(machines)
}

// The transport that calls these entry points ships separately.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "called by the linked-machine exchange")
)]
impl SharedStore {
    pub(in crate::app) async fn note_peer(
        &self,
        sender: &DaemonId,
        writer: Option<SharedWriter>,
    ) -> Result<(), RpcError> {
        let _guard = self.lock.lock().await;
        let mut state = self.load()?;
        let Some(active) = &mut state.active else {
            return Ok(());
        };
        if sender == &self.machine || writer.as_ref().is_some_and(|w| &w.machine != sender) {
            return Err(invalid("The shared writer does not match this link"));
        }
        if active.peers.get(sender) == writer.as_ref() {
            return Ok(());
        }
        if let Some(writer) = writer {
            active.peers.insert(sender.clone(), writer);
        } else {
            active.peers.remove(sender);
        }
        self.save(&state)
    }

    pub(in crate::app) async fn offer(&self) -> Result<SharedExchange, RpcError> {
        let _guard = self.lock.lock().await;
        let state = self.load()?;
        let mut exchange = SharedExchange::default();
        exchange.stops = state.stops;
        if let Some(active) = state.active {
            exchange.writer = Some(active.writer);
            exchange.records = active
                .items
                .into_values()
                .flat_map(|item| item.records)
                .collect();
        }
        Ok(exchange)
    }

    pub(super) async fn trusted(
        &self,
        machines: BTreeSet<DaemonId>,
    ) -> Result<BTreeSet<DaemonId>, RpcError> {
        let check = self.authorize;
        auth::off_workers(move || check(machines)).await?
    }

    pub(super) async fn check_route(&self, through: &BTreeSet<DaemonId>) -> Result<(), RpcError> {
        let mut route = through.clone();
        route.remove(&self.machine);
        if self.trusted(route.clone()).await? != route {
            return Err(invalid(
                "An unlinked or restricted machine passed on this change",
            ));
        }
        Ok(())
    }

    pub(in crate::app) async fn receive(
        &self,
        sender: &DaemonId,
        records: Vec<SharedRecord>,
    ) -> Result<(), RpcError> {
        let _guard = self.lock.lock().await;
        if self.load()?.active.is_none() {
            return Err(conflict());
        }
        let mut groups = BTreeMap::<_, Vec<_>>::new();
        let mut refused = None;
        for mut record in records {
            record.through.insert(sender.clone());
            if let Err(error) = self.check_route(&record.through).await {
                refused.get_or_insert(error);
                continue;
            }
            groups.entry(record.item.clone()).or_default().push(record);
        }
        // No side of a conflict may reach the file before the other
        // changes to the same item in this exchange have been merged.
        for (key, group) in groups {
            let (state, snapshot) = self.read().await?;
            if let Err(error) = self.accept(state, snapshot, key, group, Source::Link).await {
                refused.get_or_insert(error);
            }
        }
        refused.map_or(Ok(()), Err)
    }

    pub(in crate::app) async fn receive_stop(
        &self,
        sender: &DaemonId,
        mut stop: SharedStopRequest,
    ) -> Result<(), RpcError> {
        let _guard = self.lock.lock().await;
        let mut state = self.load()?;
        stop.through.insert(sender.clone());
        self.check_route(&stop.through).await?;
        if stop.target.machine == self.machine {
            if state
                .active
                .as_ref()
                .is_none_or(|a| a.writer != stop.target)
            {
                return Ok(());
            }
            state.active = None;
        } else if let Some(previous) = state.stops.iter_mut().find(|s| s.target == stop.target) {
            if previous.through == stop.through || !stop.through.is_subset(&previous.through) {
                return Ok(());
            }
            *previous = stop;
        } else if state.active.is_some() {
            state.stops.push(stop);
        } else {
            return Err(conflict());
        }
        self.save(&state)
    }
}
