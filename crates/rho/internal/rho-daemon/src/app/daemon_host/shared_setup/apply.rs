//! Both delivery paths use the same comparison and write. Only a person's
//! `follow` can approve a sensitive setting.

use super::*;
use records::Merge;

#[cfg(test)]
#[path = "apply_tests.rs"]
mod tests;

fn unusable(reason: SharedStatus) -> RpcError {
    invalid("Cannot use this value here").with_data(serde_json::json!(reason))
}

impl Item {
    fn set_pending(&mut self, reason: Option<SharedStatus>) {
        self.pending = reason;
        self.unfinished = false;
    }

    fn interrupted(&mut self) {
        self.pending = None;
        self.unfinished = true;
    }

    /// An unfinished write with a diagnostic has a displaced file to
    /// recover. Only a person can release it, never an automatic retry.
    pub(super) fn blocked(&self) -> bool {
        self.unfinished && self.pending.is_some()
    }

    pub(super) fn stranded(&mut self, message: String) {
        self.pending = Some(SharedStatus::Invalid { message });
        self.unfinished = true;
    }

    pub(super) fn should_reconsider(&self, current: Option<&SharedValue>) -> bool {
        match (&self.pending, self.candidate(), current) {
            // Both eligibility and availability can change: a hand edit
            // supersedes an approval, or a credential store opens again.
            _ if self.unfinished => false,
            (Some(_), Some(_), _) => true,
            // A temporary file edit no longer hides a newer shared change.
            (None, Some(record), Some(local)) => self.follows(local) && record.value != *local,
            _ => false,
        }
    }

    pub(super) fn recover(&mut self, current: Option<&SharedValue>) {
        let Some(intent) = self.intent.take() else {
            return;
        };
        if Some(&intent.value) == current {
            self.applied = Some(intent);
            self.unanswered = false;
            if !self.blocked() {
                self.set_pending(None);
            }
        } else if !intent.pinned && !self.blocked() {
            self.interrupted();
        }
    }

    pub(super) fn candidate(&self) -> Option<&SharedRecord> {
        let first = self.records.first()?;
        self.records
            .iter()
            .all(|r| r.value == first.value)
            .then_some(first)
    }

    pub(super) fn revoke_stale_approval(
        &mut self,
        current: Option<&SharedValue>,
        snapshot: &Snapshot,
    ) -> bool {
        let Some((local, allows)) = &self.approved else {
            return false;
        };
        let effects = self
            .candidate()
            .and_then(|r| snapshot.allows(&r.item, &r.value).ok());
        if current.is_some_and(|value| self.local(value) == *local)
            && effects.as_ref() == Some(allows)
        {
            return false;
        }
        self.approved = None;
        if !self.unfinished {
            if !current.is_some_and(|value| self.follows(value)) {
                self.pending = None;
            } else if effects.is_some_and(|list| !list.is_empty()) {
                self.pending = Some(SharedStatus::ApprovalRequired);
            }
        }
        true
    }

    fn local(&self, value: &SharedValue) -> SharedLocal {
        SharedLocal::new(
            value.clone(),
            self.applied.as_ref().map(|a| a.revision.clone()),
        )
    }

    /// Whether config.toml still has the lines following wrote, also those
    /// its value leaves out. A person may have changed those since.
    pub(super) fn untouched(&self, current: &Lines) -> bool {
        // An intent still here may be in config.toml already.
        [&self.intent, &self.applied]
            .into_iter()
            .flatten()
            .find(|last| last.lines == *current)
            .is_some_and(|last| !last.pinned)
    }

    fn follows(&self, current: &SharedValue) -> bool {
        self.applied
            .as_ref()
            .is_some_and(|a| !a.pinned && a.value == *current)
    }

    pub(super) fn view(&self, key: &SettingKey, snapshot: Option<&Snapshot>) -> SharedItem {
        let current = snapshot.and_then(|s| s.values.get(key));
        let status = match (self.records.as_slice(), &self.pending) {
            (_, Some(reason)) if self.blocked() => reason.clone(),
            ([_, _, ..], _) if self.candidate().is_none() => SharedStatus::Conflict,
            (_, Some(reason)) => reason.clone(),
            (_, None) if self.unfinished => SharedStatus::Invalid {
                message: "The write didn't finish. Check this machine's settings and retry.".into(),
            },
            ([], _) if self.applied.is_none() => SharedStatus::Separate,
            ([record, ..], _) if current.is_some_and(|v| self.follows(v) && *v == record.value) => {
                SharedStatus::Following
            }
            _ => SharedStatus::Override,
        };
        let mut view = SharedItem::new(
            key.clone(),
            current.map(|v| self.local(v)),
            self.records.clone(),
            status,
        );
        view.unanswered = self.unanswered && self.approved.is_none();
        for record in &self.records {
            if !view
                .choices
                .iter()
                .any(|choice| choice.value == record.value)
            {
                let allows = snapshot.and_then(|s| s.allows(key, &record.value).ok());
                view.choices
                    .push(SharedChoice::new(record.value.clone(), allows));
            }
        }
        view
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Source {
    Delivery,
    Edit,
    Link,
}

enum Write {
    Follow(SharedValue),
    Pin(SharedValue),
}

impl SharedStore {
    pub(in crate::app::daemon_host) async fn set(
        &self,
        query: impl Into<SharedSetQuery>,
    ) -> Result<SharedItem, RpcError> {
        let query = query.into();
        let _guard = self.lock.lock().await;
        let (mut state, snapshot) = self.read().await?;
        let (record, source) = match query.params {
            SharedSetParams::Edit {
                writer,
                item,
                seen,
                value,
                local,
            } => {
                let active = state.active(&writer)?;
                let previous = active.items.entry(item.clone()).or_default();
                if let Some(seen) = local {
                    let current = snapshot.values.get(&item).ok_or_else(conflict)?;
                    if previous.local(current) != seen || *current != value {
                        return Err(conflict());
                    }
                }
                if let Some(seen) = query.replaces {
                    let current = snapshot.values.get(&item);
                    if current.map(|value| previous.local(value)) != Some(seen) {
                        return Err(moved(SharedMoved::Local));
                    }
                }
                snapshot.validate_edit(&item, &value)?;
                let author = SharedWriter::new(
                    writer.machine,
                    format!("{}:{}", writer.generation, self.incarnation),
                );
                (
                    records::stamp(&previous.records, author, item, seen, value)?,
                    Source::Edit,
                )
            }
            SharedSetParams::Deliver { .. } if query.replaces.is_some() => {
                return Err(invalid("Only an edit can name the value it replaces"));
            }
            SharedSetParams::Deliver { writer, mut record } => {
                state.active(&writer)?;
                record.through.clear();
                (record, Source::Delivery)
            }
            _ => return Err(invalid("Unknown shared edit")),
        };
        self.accept(state, snapshot, record.item.clone(), vec![record], source)
            .await
    }

    pub(super) async fn accept(
        &self,
        mut state: State,
        snapshot: Snapshot,
        key: SettingKey,
        records: Vec<SharedRecord>,
        source: Source,
    ) -> Result<SharedItem, RpcError> {
        let active = state.active.as_mut().ok_or_else(conflict)?;
        let item = active.items.entry(key.clone()).or_default();
        let mut changed = false;
        let mut shorter = false;
        for record in records {
            if !snapshot.admits(&record) {
                return Err(invalid("This setting cannot be shared"));
            }
            match records::merge(&mut item.records, record)? {
                Merge::Older if source != Source::Link => return Err(conflict()),
                Merge::Changed => changed = true,
                Merge::ShorterRoute => shorter = true,
                Merge::Duplicate | Merge::Older => {}
            }
        }
        if changed {
            item.approved = None;
        }
        if !changed || item.blocked() {
            let view = item.view(&key, Some(&snapshot));
            if changed || shorter {
                self.save(&state)?;
            }
            return Ok(view);
        }
        // Publishing the value in use here joins it, unless it is pinned.
        let local = snapshot.values.get(&key);
        let matches = item.candidate().map(|r| &r.value) == local;
        let follows = local.is_some_and(|v| item.follows(v));
        let pinned = item.applied.as_ref().is_some_and(|a| a.pinned);
        if source == Source::Edit && matches && !follows && !pinned {
            item.applied = None;
            item.unanswered = false;
        }
        self.decide(&mut state, snapshot, key, /*record_changed*/ true)
            .await
    }

    pub(in crate::app::daemon_host) async fn follow(
        &self,
        params: SharedFollowParams,
    ) -> Result<SharedItem, RpcError> {
        let _guard = self.lock.lock().await;
        let (mut state, snapshot) = self.read().await?;
        let item = state
            .active(&params.writer)
            .map_err(|_| moved(SharedMoved::Shared))?
            .items
            .get_mut(&params.item)
            .ok_or_else(|| moved(SharedMoved::Shared))?;
        let candidate = item.candidate().ok_or_else(|| moved(SharedMoved::Shared))?;
        if item.records.len() != params.seen.len()
            || !item
                .records
                .iter()
                .all(|r| params.seen.iter().any(|s| r.same_change(s)))
        {
            return Err(moved(SharedMoved::Shared));
        }
        if !snapshot
            .values
            .get(&params.item)
            .is_some_and(|v| item.local(v) == params.local)
        {
            return Err(moved(SharedMoved::Local));
        }
        let effects = snapshot
            .allows(&params.item, &candidate.value)
            .map_err(unusable)?;
        if effects != params.allows {
            return Err(moved(SharedMoved::Allows));
        }
        item.approved = Some((params.local, params.allows));
        self.decide(
            &mut state,
            snapshot,
            params.item,
            /*record_changed*/ true,
        )
        .await
    }

    pub(super) async fn reconsider(
        &self,
        mut state: State,
        snapshot: Snapshot,
        key: SettingKey,
    ) -> Result<bool, RpcError> {
        let item = &state.active.as_ref().ok_or_else(conflict)?.items[&key];
        if item.blocked() {
            return Ok(false);
        }
        if item.candidate().is_none() {
            return Ok(false);
        }
        self.decide(
            &mut state,
            snapshot,
            key.clone(),
            /*record_changed*/ false,
        )
        .await?;
        Ok(state.active.as_ref().ok_or_else(conflict)?.items[&key].unfinished)
    }

    async fn decide(
        &self,
        state: &mut State,
        snapshot: Snapshot,
        key: SettingKey,
        record_changed: bool,
    ) -> Result<SharedItem, RpcError> {
        let active = state.active.as_mut().ok_or_else(conflict)?;
        let item = active.items.get_mut(&key).ok_or_else(conflict)?;
        let current = snapshot.values.get(&key);
        // Until answered, even if the shared value passes through this one.
        item.unanswered |= item.applied.is_none()
            && current.is_some_and(|v| item.candidate().is_none_or(|r| r.value != *v));
        let pending = match (item.candidate(), current) {
            (Some(_), None) => Some(SharedStatus::UpdateRequired),
            (Some(record), Some(local))
                if item.approved.is_some()
                    || item.follows(local)
                    || (item.applied.is_none() && !item.unanswered && *local == record.value) =>
            {
                let value = &record.value;
                let route = item
                    .records
                    .iter()
                    .flat_map(|r| r.through.iter().cloned())
                    .collect::<std::collections::BTreeSet<_>>();
                if !route.is_empty() {
                    if let Err(error) = self.check_route(&route).await {
                        if item.approved.is_some() && record_changed {
                            return Err(error);
                        }
                        let view = item.view(&key, Some(&snapshot));
                        if record_changed {
                            self.save(state)?;
                        }
                        return Ok(view);
                    }
                }
                match snapshot.allows(&key, value) {
                    Err(reason) => Some(reason),
                    Ok(effects)
                        if !effects.is_empty()
                            && !item.approved.as_ref().is_some_and(|(seen, allowed)| {
                                *seen == item.local(local) && *allowed == effects
                            }) =>
                    {
                        Some(SharedStatus::ApprovalRequired)
                    }
                    _ => match snapshot.usable(&key, value).await {
                        Err(reason) => Some(reason),
                        Ok(()) => {
                            let write = Write::Follow(value.clone());
                            return self.commit(state, snapshot, key, write).await;
                        }
                    },
                }
            }
            _ => None,
        };
        let changed = record_changed || item.pending != pending || item.unfinished;
        item.set_pending(pending);
        let view = item.view(&key, Some(&snapshot));
        if changed {
            self.save(state)?;
        }
        Ok(view)
    }

    pub(in crate::app::daemon_host) async fn only_here(
        &self,
        params: SharedOnlyHereParams,
    ) -> Result<SharedItem, RpcError> {
        let _guard = self.lock.lock().await;
        let (mut state, snapshot) = self.read().await?;
        let key = params.item;
        let item = state
            .active(&params.writer)?
            .items
            .entry(key.clone())
            .or_default();
        records::observed(&item.records, &params.seen)?;
        let current = snapshot.values.get(&key).ok_or_else(conflict)?;
        if item.local(current) != params.local {
            return Err(conflict());
        }
        snapshot
            .usable(&key, &params.value)
            .await
            .map_err(unusable)?;
        item.approved = None;
        self.commit(&mut state, snapshot, key, Write::Pin(params.value))
            .await
    }

    async fn commit(
        &self,
        state: &mut State,
        mut snapshot: Snapshot,
        key: SettingKey,
        write: Write,
    ) -> Result<SharedItem, RpcError> {
        let pinned = matches!(write, Write::Pin(_));
        let (Write::Follow(value) | Write::Pin(value)) = write;
        let item = state.active.as_mut().unwrap().items.get_mut(&key).unwrap();
        let current = &snapshot.values[&key];
        let before = snapshot.before(current);
        let applied = |lines| Applied {
            value: value.clone(),
            lines,
            pinned,
            revision: Uuid::new_v4().to_string(),
        };
        if *current == value {
            if !pinned && !item.follows(current) {
                // Nothing replaced since the person's own choice of it.
                item.before = None;
            }
            // Nothing is written, so what a person changed since the last
            // write must still show.
            let written = item.applied.take().filter(|last| last.value == value);
            item.applied = Some(applied(written.map_or(before.lines, |last| last.lines)));
            item.set_pending(None);
        } else {
            let (next, _) = snapshot.preview(&key, &value).map_err(unusable)?;
            if !pinned && (!item.untouched(&before.lines) || item.before.is_none()) {
                item.before = Some(before);
            }
            item.intent = Some(applied(Lines::of(&next, &value)));
            let recovery = state.active.as_ref().and_then(Active::recovery);
            // If a displaced file disappears again before the locked read,
            // reject the edit, including the new record and intent.
            let prior = recovery.as_ref().map(|_| self.load()).transpose()?;
            state_file::write(&self.path, state).map_err(storage_error)?;
            let result = snapshot
                .write(&self.config, &next, recovery.as_deref())
                .await;
            let item = state.active.as_mut().unwrap().items.get_mut(&key).unwrap();
            match result {
                Ok(WriteOutcome::Saved) => {}
                Ok(WriteOutcome::Stranded(error)) => {
                    // Keep the intent until the next settled read can tell
                    // whether this write landed. The backup is the only
                    // copy of the competing edit.
                    item.stranded(error.message.clone());
                    if pinned {
                        self.save(state)?;
                        return Err(error);
                    }
                    let view = item.view(&key, None);
                    self.save(state)?;
                    return Ok(view);
                }
                Err(error) => {
                    if let Some(prior) = prior {
                        state_file::write(&self.path, &prior).map_err(storage_error)?;
                        return Err(error.into());
                    }
                    item.intent = None;
                    if pinned {
                        self.save(state)?;
                        return Err(error.into());
                    }
                    // The shared record is durable. A failed config write is
                    // a pending local result, not a rejected shared edit.
                    item.interrupted();
                    self.save(state)?;
                    let refreshed = match error {
                        ReadError::StillSaving(_) => None,
                        ReadError::Other(_) => {
                            registry::read(&self.config, recovery.as_deref()).await.ok()
                        }
                    };
                    return Ok(
                        state.active.as_ref().unwrap().items[&key].view(&key, refreshed.as_ref())
                    );
                }
            }
            item.applied = item.intent.take();
            item.set_pending(None);
            snapshot.values.insert(key.clone(), value);
        }
        let item = state.active.as_mut().unwrap().items.get_mut(&key).unwrap();
        item.approved = None;
        item.unanswered = false;
        self.save(state)?;
        Ok(state.active.as_ref().unwrap().items[&key].view(&key, Some(&snapshot)))
    }
}
