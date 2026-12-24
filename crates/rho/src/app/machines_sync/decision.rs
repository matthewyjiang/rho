//! A person's answer about one setting, as the daemon takes it.
//!
//! Changing the value all machines share and using it here are two calls.
//! Only the second (`rho/shared/follow`) is a yes to what a value allows
//! here, so [`Decision::follow_up`] never sends one for anything the person
//! wasn't shown.

use rho_protocol::methods::{
    SharedCount, SharedEffect, SharedFollowParams, SharedOnlyHereParams, SharedSetParams,
    SharedValue, SharedWriter,
};

use super::view::{Setting, Side, Standing};

/// What a person decided about a [`Setting`] as they saw it. The daemon
/// refuses it if the setting changed since.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Decision {
    /// Use the shared value here too: the answer to a difference, to an
    /// approval and to an override, and how one that failed is tried again.
    UseShared,
    /// Use this machine's value on all machines, this one included. Another
    /// machine with an override keeps it.
    ShareMine,
    /// Keep this machine's value here, as an override.
    KeepMine,
    /// Use this value of a conflict on all machines, this one included, also
    /// after it kept its own. Another machine with an override keeps it.
    Pick(Side),
}

/// The first call that carries a [`Decision`] out.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Request {
    /// Change the shared value; [`Decision::follow_up`] then uses it here.
    Publish(SharedSetParams),
    Follow(SharedFollowParams),
    OnlyHere(SharedOnlyHereParams),
}

impl Decision {
    /// The call that makes this decision about `setting`, on a machine that
    /// syncs as `writer`; `None` when the setting's standing leaves nothing
    /// of the kind to decide.
    pub(super) fn request(&self, setting: &Setting, writer: &SharedWriter) -> Option<Request> {
        let item = &setting.item;
        // Every record's counts, duplicates included, as the daemon compares
        // them with its own.
        let seen: Vec<SharedCount> = (item.records.iter())
            .flat_map(|record| record.counts.iter().cloned())
            .collect();
        let publish = |value: SharedValue, local| {
            Request::Publish(SharedSetParams::Edit {
                writer: writer.clone(),
                item: item.item.clone(),
                seen: seen.clone(),
                value,
                local,
            })
        };
        Some(match self {
            Self::UseShared => {
                let allows = setting.effects(setting.settled_value()?)?.to_vec();
                Request::Follow(follow(setting, writer, allows)?)
            }
            Self::ShareMine => {
                let local = item.local.clone()?;
                publish(local.value.clone(), Some(local))
            }
            Self::Pick(side) => publish(side.value.clone(), None),
            Self::KeepMine => {
                let local = item.local.clone()?;
                let value = local.value.clone();
                Request::OnlyHere(SharedOnlyHereParams::new(
                    writer.clone(),
                    item.item.clone(),
                    seen,
                    local,
                    value,
                ))
            }
        })
    }

    /// The call that uses the value just published here too, from `now`, the
    /// daemon's answer; `None` where it is used already, or where the person
    /// still has to be asked: the value here changed, or it allows something
    /// they weren't shown.
    pub(super) fn follow_up(
        &self,
        seen: &Setting,
        now: &Setting,
        writer: &SharedWriter,
    ) -> Option<SharedFollowParams> {
        let value = now.settled_value()?;
        let picked = match self {
            Self::ShareMine => &seen.item.local.as_ref()?.value,
            Self::Pick(side) => &side.value,
            Self::UseShared | Self::KeepMine => return None,
        };
        let waits = match now.standing {
            Standing::Undecided { .. } | Standing::Approval { .. } | Standing::Override { .. } => {
                true
            }
            Standing::NotShared
            | Standing::Same
            | Standing::Conflict { .. }
            | Standing::Waiting { .. } => false,
        };
        let allows = now.effects(value)?;
        // This machine's own value was shown as itself, which allows nothing.
        let shown = seen.effects(picked).unwrap_or_default();
        (waits && value == picked && now.item.local == seen.item.local && allows == shown)
            .then(|| follow(now, writer, allows.to_vec()))
            .flatten()
    }
}

/// Uses the shared value of `setting` here, agreeing to `allows`.
fn follow(
    setting: &Setting,
    writer: &SharedWriter,
    allows: Vec<SharedEffect>,
) -> Option<SharedFollowParams> {
    let item = &setting.item;
    Some(SharedFollowParams::new(
        writer.clone(),
        item.item.clone(),
        item.records.clone(),
        item.local.clone()?,
        allows,
    ))
}
