//! The current changes to one item. Each covers its own causal past,
//! never a change made independently, regardless of arrival order.

use std::{collections::BTreeMap, num::NonZeroU64};

use super::{conflict, invalid, RpcError};
use rho_protocol::methods::{SettingKey, SharedCount, SharedRecord, SharedValue, SharedWriter};

type Counts = BTreeMap<SharedWriter, NonZeroU64>;

fn counts(entries: &[SharedCount]) -> Result<Counts, RpcError> {
    let mut result = Counts::new();
    for entry in entries {
        if result.insert(entry.writer.clone(), entry.count).is_some() {
            return Err(invalid("Duplicate writer count"));
        }
    }
    Ok(result)
}

pub(super) fn observed(records: &[SharedRecord], seen: &[SharedCount]) -> Result<(), RpcError> {
    let mut expected: Vec<_> = records.iter().flat_map(|r| &r.counts).collect();
    let mut provided: Vec<_> = seen.iter().collect();
    expected.sort_by_key(|c| (&c.writer, c.count));
    provided.sort_by_key(|c| (&c.writer, c.count));
    if expected != provided {
        return Err(conflict());
    }
    Ok(())
}

fn maxima(records: &[SharedRecord]) -> Counts {
    let mut current = Counts::new();
    for count in records.iter().flat_map(|r| &r.counts) {
        let n = current.entry(count.writer.clone()).or_insert(count.count);
        *n = (*n).max(count.count);
    }
    current
}

pub(super) fn stamp(
    records: &[SharedRecord],
    writer: SharedWriter,
    item: SettingKey,
    seen: Vec<SharedCount>,
    value: SharedValue,
) -> Result<SharedRecord, RpcError> {
    observed(records, &seen)?;
    let mut clock = maxima(records);
    let n = clock.get(&writer).map_or(0, |count| count.get());
    let next = n
        .checked_add(1)
        .and_then(NonZeroU64::new)
        .ok_or_else(|| invalid("Writer count exhausted"))?;
    clock.insert(writer.clone(), next);
    let record = SharedRecord::new(
        item,
        value,
        writer,
        clock
            .into_iter()
            .map(|(writer, n)| SharedCount::new(writer, n))
            .collect(),
    );
    Ok(record)
}

pub(super) enum Merge {
    Changed,
    ShorterRoute,
    Duplicate,
    Older,
}

pub(super) fn merge(
    records: &mut Vec<SharedRecord>,
    mut incoming: SharedRecord,
) -> Result<Merge, RpcError> {
    let clock = counts(&incoming.counts)?;
    if !clock.contains_key(&incoming.writer) {
        return Err(invalid("Invalid shared record"));
    }
    incoming.counts.sort_by(|a, b| a.writer.cmp(&b.writer));
    let mut kept = Vec::new();
    for old in records.iter_mut() {
        if old.same_change(&incoming) {
            if incoming.through.len() < old.through.len()
                && incoming.through.is_subset(&old.through)
            {
                old.through = incoming.through;
                return Ok(Merge::ShorterRoute);
            }
            return Ok(Merge::Duplicate);
        }
        if old.covers(&incoming) {
            return Ok(Merge::Older);
        }
        if incoming.covers(old) {
            continue;
        }
        kept.push(old.clone());
    }
    kept.push(incoming);
    *records = kept;
    Ok(Merge::Changed)
}
