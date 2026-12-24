//! Both delivery paths use the same comparison and write. Only an explicit
//! change from a person can approve a sensitive setting.

use super::*;
use records::Merge;

#[cfg(test)]
#[path = "apply_tests.rs"]
mod tests;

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
        match (&self.pending, self.records.as_slice(), current) {
            // Both eligibility and availability can change: a hand edit
            // supersedes an approval, or a credential store opens again.
            _ if self.unfinished => false,
            (Some(_), [_], _) => true,
            // A temporary file edit no longer hides a newer shared change.
            (None, [record], Some(local)) => self.follows(local) && record.value != *local,
            _ => false,
        }
    }

    pub(super) fn recover(&mut self, current: Option<&SharedValue>) {
        let Some(intent) = self.intent.take() else {
            return;
        };
        if Some(&intent.value) == current {
            self.applied = Some(intent);
            if !self.blocked() {
                self.set_pending(None);
            }
        } else if !intent.pinned && !self.blocked() {
            self.interrupted();
        }
    }

    pub(super) fn revoke_stale_approval(
        &mut self,
        current: Option<&SharedValue>,
        writer: &SharedWriter,
        snapshot: &Snapshot,
    ) -> bool {
        let Some(approved) = &self.approved else {
            return false;
        };
        if current.is_some_and(|value| self.local(value) == *approved) {
            return false;
        }
        self.approved = None;
        if !self.unfinished {
            self.pending = match (self.records.as_slice(), current) {
                ([_], None) => Some(SharedStatus::UpdateRequired),
                ([record], Some(local)) if self.accepts(local, record, writer) => {
                    if snapshot.requires_approval(&record.item, &record.value) {
                        Some(SharedStatus::ApprovalRequired)
                    } else {
                        self.pending.take()
                    }
                }
                _ => None,
            };
        }
        true
    }

    fn local(&self, value: &SharedValue) -> SharedLocal {
        SharedLocal::new(
            value.clone(),
            self.applied.as_ref().map(|a| a.revision.clone()),
        )
    }

    fn follows(&self, current: &SharedValue) -> bool {
        self.applied
            .as_ref()
            .is_some_and(|a| !a.pinned && a.value == *current)
    }

    pub(super) fn view(&self, key: &SettingKey, current: Option<&SharedValue>) -> SharedItem {
        let status = match (self.records.as_slice(), &self.pending) {
            (_, Some(reason)) if self.blocked() => reason.clone(),
            ([_, _, ..], _) => SharedStatus::Conflict,
            (_, Some(reason)) => reason.clone(),
            (_, None) if self.unfinished => SharedStatus::Invalid {
                message: "The write didn't finish. Check this machine's settings and retry.".into(),
            },
            ([], _) if self.applied.is_none() => SharedStatus::Separate,
            ([record], _) if current.is_some_and(|v| self.follows(v) && *v == record.value) => {
                SharedStatus::Following
            }
            _ => SharedStatus::Override,
        };
        SharedItem::new(
            key.clone(),
            current.map(|v| self.local(v)),
            self.records.clone(),
            status,
        )
    }

    fn accepts(&self, current: &SharedValue, record: &SharedRecord, writer: &SharedWriter) -> bool {
        if record
            .overrides
            .iter()
            .any(|o| o.target == *writer && o.seen == self.local(current))
        {
            return true;
        }
        self.follows(current)
            || (record.value == *current && !self.applied.as_ref().is_some_and(|a| a.pinned))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Source {
    Approved,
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
        params: SharedSetParams,
    ) -> Result<SharedItem, RpcError> {
        let _guard = self.lock.lock().await;
        let (mut state, snapshot) = self.read().await?;
        let (record, source) = match params {
            SharedSetParams::Edit {
                writer,
                item,
                seen,
                value,
                overrides,
            } => {
                let active = state.active(&writer)?;
                let previous = active.items.entry(item.clone()).or_default();
                // Stamping can carry forward an older override. Only the
                // entry supplied with this edit expresses approval here.
                let source = if snapshot.values.get(&item).is_some_and(|current| {
                    overrides.iter().any(|entry| {
                        entry.target == writer && entry.seen == previous.local(current)
                    })
                }) {
                    Source::Approved
                } else {
                    Source::Edit
                };
                let author = SharedWriter::new(
                    writer.machine,
                    format!("{}:{}", writer.generation, self.incarnation),
                );
                (
                    records::stamp(&previous.records, author, item, seen, value, overrides)?,
                    source,
                )
            }
            SharedSetParams::Deliver { writer, mut record } => {
                let active = state.active(&writer)?;
                let item = active.items.entry(record.item.clone()).or_default();
                let stale = record.overrides.iter().any(|entry| {
                    entry.target == writer
                        && snapshot
                            .values
                            .get(&record.item)
                            .is_none_or(|current| entry.seen != item.local(current))
                });
                record.through.clear();
                (
                    record,
                    if stale {
                        Source::Edit
                    } else {
                        Source::Approved
                    },
                )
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
        if source == Source::Link && (!changed || item.blocked()) {
            let view = item.view(&key, snapshot.values.get(&key));
            if changed || shorter {
                self.save(&state)?;
            }
            return Ok(view);
        }
        self.decide(
            &mut state,
            snapshot,
            key,
            /*approve*/ source == Source::Approved,
            /*record_changed*/ changed || shorter,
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
        let [single] = &item.records[..] else {
            return Ok(false);
        };
        if !single.through.is_empty() && self.check_route(&single.through).await.is_err() {
            return Ok(false);
        }
        self.decide(
            &mut state,
            snapshot,
            key.clone(),
            /*approve*/ false,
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
        approve: bool,
        record_changed: bool,
    ) -> Result<SharedItem, RpcError> {
        let active = state.active.as_mut().ok_or_else(conflict)?;
        let item = active.items.get_mut(&key).ok_or_else(conflict)?;
        let current = snapshot.values.get(&key);
        let mut consent_changed = false;
        let pending = match (item.records.as_slice(), current) {
            ([_], None) => Some(SharedStatus::UpdateRequired),
            ([record], Some(local)) if item.accepts(local, record, &active.writer) => {
                let value = &record.value;
                if approve && item.approved.is_none() {
                    item.approved = Some(item.local(local));
                    consent_changed = true;
                }
                if item.approved.is_none() && snapshot.requires_approval(&key, value) {
                    // An invalid group cannot be approved into validity.
                    Some(
                        snapshot
                            .check(&key, value)
                            .err()
                            .unwrap_or(SharedStatus::ApprovalRequired),
                    )
                } else if let Err(reason) = snapshot.usable(&key, value).await {
                    Some(reason)
                } else {
                    let write = Write::Follow(value.clone());
                    return self.commit(state, snapshot, key, write).await;
                }
            }
            _ => None,
        };
        let changed =
            record_changed || consent_changed || item.pending != pending || item.unfinished;
        item.set_pending(pending);
        let view = item.view(&key, current);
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
            .map_err(|_| invalid("Cannot use this value here"))?;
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
        let next = Applied {
            value: value.clone(),
            pinned,
            revision: Uuid::new_v4().to_string(),
        };
        if *current == value {
            item.applied = Some(next);
            item.set_pending(None);
        } else {
            if !pinned && (!item.follows(current) || item.before.is_none()) {
                item.before = Some(current.clone());
            }
            item.intent = Some(next);
            let recovery = state.active.as_ref().and_then(Active::recovery);
            // If a displaced file disappears again before the locked read,
            // reject the edit, including the new record and intent.
            let prior = recovery.as_ref().map(|_| self.load()).transpose()?;
            state_file::write(&self.path, state).map_err(storage_error)?;
            let result = snapshot
                .write(&self.config, &key, &value, recovery.as_deref())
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
                    let current = refreshed.as_ref().and_then(|s| s.values.get(&key));
                    return Ok(state.active.as_ref().unwrap().items[&key].view(&key, current));
                }
            }
            item.applied = item.intent.take();
            item.set_pending(None);
            snapshot.values.insert(key.clone(), value);
        }
        state
            .active
            .as_mut()
            .unwrap()
            .items
            .get_mut(&key)
            .unwrap()
            .approved = None;
        self.save(state)?;
        Ok(state.active.as_ref().unwrap().items[&key].view(&key, snapshot.values.get(&key)))
    }
}
