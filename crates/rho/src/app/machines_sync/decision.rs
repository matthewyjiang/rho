//! A person's answer about one setting, as the daemon takes it.
//!
//! Changing the value all machines share and using it here are two calls.
//! Only the second (`rho/shared/follow`) is a yes to what a value allows
//! here, so [`Decision::follow_up`] never sends one for anything the person
//! wasn't shown.

use rho_protocol::{
    methods::{
        SharedCount, SharedEffect, SharedFollowParams, SharedLocal, SharedOnlyHereParams,
        SharedSetParams, SharedSetQuery, SharedValue, SharedWriter,
    },
    SettingChange,
};

use super::{
    keys::{names_itself, replaced},
    view::{Setting, Side, Standing},
};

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
    /// Make this change on all machines, and nothing else of its group. One
    /// with an override keeps it, this one too, unless that is the value it
    /// has. A conflict or an approval is to be answered first: the rest of
    /// the group would go along unseen. So would values this machine keeps
    /// for itself ([`Setting::keeps_group`]): see [`Self::ForAllWithKept`].
    ForAll(SettingChange),
    /// [`Self::ForAll`], after the person agreed that the values this machine
    /// keeps for itself are shared. It goes on keeping them, whatever they
    /// are.
    ForAllWithKept(SettingChange),
    /// Make this change on this machine only, as an override.
    OnlyHere(SettingChange),
}

/// The first call that carries a [`Decision`] out.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Request {
    /// Change the shared value; [`Decision::follow_up`] then uses it here.
    Publish(SharedSetQuery),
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
        let publish = |value: SharedValue, local: Option<SharedLocal>| {
            // `local` holds the daemon to the value here too.
            let replaces = item.local.clone().filter(|_| local.is_none());
            let edit = SharedSetParams::Edit {
                writer: writer.clone(),
                item: item.item.clone(),
                seen: seen.clone(),
                value,
                local,
            };
            Request::Publish(SharedSetQuery::new(edit, replaces))
        };
        let only_here = |local: &SharedLocal, value| {
            Request::OnlyHere(SharedOnlyHereParams::new(
                writer.clone(),
                item.item.clone(),
                seen.clone(),
                local.clone(),
                value,
            ))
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
                let local = item.local.as_ref()?;
                only_here(local, local.value.clone())
            }
            Self::OnlyHere(change) => {
                let local = item.local.as_ref()?;
                only_here(local, replaced(&local.value, change)?)
            }
            Self::ForAll(_) if setting.keeps_group() => return None,
            Self::ForAll(change) | Self::ForAllWithKept(change) => match setting.standing {
                Standing::Conflict { .. } | Standing::Approval { .. } => return None,
                // The first to share it, and with it the rest of its group.
                Standing::NotShared => publish(replaced(setting.here()?, change)?, None),
                Standing::Same
                | Standing::Undecided { .. }
                | Standing::Override { .. }
                | Standing::Waiting { .. } => {
                    publish(replaced(setting.settled_value()?, change)?, None)
                }
            },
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
        let (value, local) = (now.settled_value()?, now.item.local.as_ref()?);
        let (picked, ends_override) = match self {
            Self::ShareMine => (seen.item.local.as_ref()?.value.clone(), true),
            Self::Pick(side) => (side.value.clone(), true),
            // The rest of its group may still wait for a person here, so
            // only when the change is all that differs.
            Self::ForAll(change) => (replaced(&local.value, change)?, local.value == *value),
            Self::ForAllWithKept(_) | Self::UseShared | Self::KeepMine | Self::OnlyHere(_) => {
                return None
            }
        };
        let waits = match now.standing {
            Standing::Undecided { .. } | Standing::Approval { .. } => true,
            Standing::Override { .. } => ends_override,
            Standing::NotShared
            | Standing::Same
            | Standing::Conflict { .. }
            | Standing::Waiting { .. } => false,
        };
        let allows = now.effects(value)?;
        let shown = match self {
            Self::ForAll(change) => allows.iter().all(|effect| names_itself(change, effect)),
            // This machine's own value was shown as itself, which allows
            // nothing.
            _ => allows == seen.effects(&picked).unwrap_or_default(),
        };
        (waits && shown && *value == picked && now.item.local == seen.item.local)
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
