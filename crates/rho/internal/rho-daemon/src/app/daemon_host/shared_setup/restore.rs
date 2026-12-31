//! What putting back the settings that syncing replaced here does. What a
//! person is told of it and what [`SharedStore::stop`] writes come from one
//! plan, so they can't differ.

use super::{registry::Setup, *};

/// The setup a restore writes, and which settings it puts back.
pub(super) struct Restore {
    pub(super) next: Setup,
    pub(super) restored: Vec<SettingKey>,
    /// Left as they are: a person changed them since, or what they were
    /// can't be used any more.
    pub(super) skipped: Vec<SettingKey>,
}

impl Restore {
    /// What it allows that the setup in `snapshot`, which it was planned
    /// for, doesn't.
    pub(super) fn allows(&self, snapshot: &Snapshot) -> Vec<SharedEffect> {
        snapshot.setup_allows(&self.next, &self.restored)
    }
}

/// What a restore does to the config.toml in `snapshot`, all of it in one
/// write.
pub(super) fn planned_restore(active: &Active, snapshot: &Snapshot) -> Restore {
    let mut plan = Restore {
        next: snapshot.setup(),
        restored: Vec::new(),
        skipped: Vec::new(),
    };
    let mut items: Vec<_> = active.items.iter().collect();
    // A classifier may take what it leaves out from this one.
    items.sort_by_key(|(key, _)| key.as_str() != CONVERSATION_MODEL);
    for (key, item) in items {
        if item.blocked() {
            plan.skipped.push(key.clone());
            continue;
        }
        let Some(before) = &item.before else { continue };
        let current = snapshot.lines_now(before);
        if current == before.lines {
            continue;
        }
        let restored = (item.untouched(&current))
            .then(|| snapshot.restore(&plan.next, before))
            .flatten();
        if let Some(setup) = restored {
            plan.next = setup;
            plan.restored.push(key.clone());
        } else {
            plan.skipped.push(key.clone());
        }
    }
    plan
}
