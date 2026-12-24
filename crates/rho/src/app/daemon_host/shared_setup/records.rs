//! The current changes to one item. Each covers its own causal past,
//! never a change made independently, regardless of arrival order.

use std::{collections::BTreeMap, num::NonZeroU64};

use super::{conflict, invalid, RpcError};
use rho_protocol::methods::{
    SettingKey, SharedCount, SharedOverride, SharedRecord, SharedValue, SharedWriter,
};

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

fn covers(a: &Counts, b: &Counts) -> bool {
    b.iter().all(|(writer, count)| a.get(writer) >= Some(count))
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
    mut overrides: Vec<SharedOverride>,
) -> Result<SharedRecord, RpcError> {
    observed(records, &seen)?;
    let mut clock = maxima(records);
    let n = clock.get(&writer).map_or(0, |count| count.get());
    let next = n
        .checked_add(1)
        .and_then(NonZeroU64::new)
        .ok_or_else(|| invalid("Writer count exhausted"))?;
    clock.insert(writer.clone(), next);
    let mut record = SharedRecord::new(
        item,
        value,
        writer,
        clock
            .into_iter()
            .map(|(writer, n)| SharedCount::new(writer, n))
            .collect(),
    );
    // Carry consent for an offline machine forward. Never pick between
    // incompatible consents when resolving a conflict.
    for previous in records.iter().flat_map(|r| &r.overrides) {
        if !overrides.iter().any(|o| o.target == previous.target)
            && records.iter().all(|r| r.overrides.contains(previous))
        {
            overrides.push(previous.clone());
        }
    }
    record.overrides = overrides;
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
    incoming.overrides.sort_by(|a, b| a.target.cmp(&b.target));
    if incoming
        .overrides
        .windows(2)
        .any(|p| p[0].target == p[1].target)
    {
        return Err(invalid("Duplicate override target"));
    }
    let mut kept = Vec::new();
    for old in records.iter_mut() {
        let prior = counts(&old.counts)?;
        if prior == clock {
            // A restored home can reuse a count. Equal counts alone do
            // not prove that two values are the same change.
            if old.writer == incoming.writer
                && old.value == incoming.value
                && old.overrides == incoming.overrides
            {
                if incoming.through.len() < old.through.len()
                    && incoming.through.is_subset(&old.through)
                {
                    old.through = incoming.through;
                    return Ok(Merge::ShorterRoute);
                }
                return Ok(Merge::Duplicate);
            }
        } else if covers(&prior, &clock) {
            return Ok(Merge::Older);
        } else if covers(&clock, &prior) {
            continue;
        }
        kept.push(old.clone());
    }
    kept.push(incoming);
    *records = kept;
    Ok(Merge::Changed)
}
