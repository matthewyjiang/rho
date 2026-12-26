//! Freeze choices before the first removal, including choices inherited through
//! another deletion in the batch. Only the removal commits a staged fallback.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use anyhow::Context;

use super::{is_in_use, BatchDelete};
use crate::session::{
    child_choice::SavedChoice,
    index,
    lease::{self, LeasePurpose},
    persistence::{workspace_key, ResolvedSession},
    Session, SessionTarget,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Check,
    Stage,
}

#[derive(Default)]
pub(super) struct Settlements {
    followers: HashMap<String, Vec<ResolvedSession>>,
    inherited: HashMap<PathBuf, anyhow::Result<Option<String>>>,
    starters: HashMap<PathBuf, String>,
    by_id: HashMap<String, Vec<ResolvedSession>>,
}

impl BatchDelete<'_> {
    /// Reconcile once, including cross-workspace followers whose initial
    /// index update failed. No index lock survives a query. Only the normal
    /// delete traversal takes leases, not one file descriptor per target.
    pub(super) fn prepare_choices<'t>(
        &mut self,
        targets: &'t [SessionTarget],
    ) -> anyhow::Result<Vec<&'t SessionTarget>> {
        if targets.is_empty() {
            return Ok(Vec::new());
        }
        let mut by_id = HashMap::<String, Vec<ResolvedSession>>::new();
        let mut starters = HashMap::new();
        for row in index::list_all_when(
            self.session_root,
            index::WhenBusy::Wait,
            index::Messages::LeftOut,
            index::FileCheck::Every,
        )? {
            self.synced_workspaces.insert(workspace_key(&row.cwd));
            let session = ResolvedSession {
                id: row.id,
                cwd: row.cwd,
                path: row.path,
            };
            if let Some(starter) = row.started_by {
                starters.insert(session.path.clone(), starter.clone());
                self.choices
                    .followers
                    .entry(starter)
                    .or_default()
                    .push(session.clone());
            }
            by_id.entry(session.id.clone()).or_default().push(session);
        }
        if self.choices.followers.is_empty() {
            return Ok(targets.iter().collect());
        }
        let home = self
            .session_root
            .parent()
            .context("session root has no parent")?;
        let wanted: HashSet<_> = targets.iter().collect();
        let mut before = HashMap::<_, Vec<_>>::new();
        let mut pending: Vec<_> = targets
            .iter()
            .rev()
            .map(|root| (root, root.clone()))
            .collect();
        let mut seen = HashSet::new();
        let mut resolved = HashMap::new();
        while let Some((root, target)) = pending.pop() {
            if !seen.insert(target.clone()) {
                continue;
            }
            pending.extend(
                index::child_summaries(self.session_root, &target)?
                    .into_iter()
                    .map(|child| (root, child.target())),
            );
            let Some(children) = self.choices.followers.get(&target.id) else {
                continue;
            };
            // An owned fork or subagent disappears with its root; try its
            // targeted followers before deleting that root, too.
            for child in children {
                let key = SessionTarget::new(&child.id, &child.cwd);
                if let Some(&next) = wanted.get(&key) {
                    before.entry(root).or_default().push(next);
                }
            }
            for session in by_id
                .get(&target.id)
                .into_iter()
                .flatten()
                .filter(|s| s.cwd == target.cwd)
            {
                let Some(parent) = starters.get(&session.path).and_then(|id| by_id.get(id)) else {
                    continue;
                };
                let source = match parent.as_slice() {
                    [parent] => resolve(parent, home, &starters, &by_id, &mut resolved),
                    _ => Err(anyhow::anyhow!(
                        "starter of '{}' is saved in multiple workspaces",
                        session.id
                    )),
                };
                self.choices.inherited.insert(session.path.clone(), source);
            }
        }
        self.choices.starters = starters;
        self.choices.by_id = by_id;
        Ok(Settlements::followers_first(targets, &before))
    }
}

fn resolve<'a>(
    mut session: &'a ResolvedSession,
    home: &Path,
    starters: &HashMap<PathBuf, String>,
    by_id: &'a HashMap<String, Vec<ResolvedSession>>,
    resolved: &mut HashMap<PathBuf, Option<String>>,
) -> anyhow::Result<Option<String>> {
    let mut chain = HashSet::new();
    let source = loop {
        if let Some(record) = resolved.get(&session.path) {
            break record.clone();
        }
        anyhow::ensure!(
            chain.insert(session.path.clone()),
            "starter cycle at '{}'",
            session.id
        );
        let choice = SavedChoice::read(session, home)?;
        let Some(starter) = starters.get(&session.path).filter(|_| choice.follows) else {
            break choice.record;
        };
        let Some(matches) = by_id.get(starter) else {
            // Already removed outside rho: this session's own fallback wins.
            break choice.record;
        };
        let [parent] = matches.as_slice() else {
            anyhow::bail!("starter '{starter}' is saved in multiple workspaces");
        };
        session = parent;
    };
    for path in chain {
        resolved.insert(path, source.clone());
    }
    Ok(source)
}

impl Settlements {
    /// Try a targeted follower first. If its delete fails it still needs a
    /// fallback; if it succeeds we never have to write it, even if header-only.
    fn followers_first<'t>(
        targets: &'t [SessionTarget],
        before: &HashMap<&'t SessionTarget, Vec<&'t SessionTarget>>,
    ) -> Vec<&'t SessionTarget> {
        if before.is_empty() {
            return targets.iter().collect();
        }
        let mut seen = HashSet::new();
        let mut ordered = Vec::new();
        for root in targets {
            let mut stack = vec![(root, false)];
            while let Some((target, visited)) = stack.pop() {
                if visited {
                    ordered.push(target);
                } else if seen.insert(target) {
                    stack.push((target, true));
                    for &next in before.get(target).into_iter().flatten() {
                        stack.push((next, false));
                    }
                }
            }
        }
        ordered
    }

    pub(super) fn settle(
        &self,
        root: &Path,
        starter: &ResolvedSession,
        phase: Phase,
    ) -> anyhow::Result<()> {
        let Some(children) = self.followers.get(&starter.id) else {
            return Ok(());
        };
        let home = root.parent().context("session root has no parent")?;
        // An ancestor outside this batch may have changed since planning.
        // Read again under the starter lease, and refuse a concurrent edit
        // during staging rather than commit an obsolete permission mode.
        let source = self.source(starter, home);
        for child in children {
            settle_child(root, home, child, &source, phase).map_err(|error| {
                if is_in_use(&error) {
                    error.context(format!(
                        "close child session '{}' and retry to keep its settings from '{}'",
                        child.id, starter.id
                    ))
                } else {
                    error.context(format!(
                        "could not preserve defaults for child session '{}' of '{}'",
                        child.id, starter.id
                    ))
                }
            })?;
        }
        if let Ok(before) = source {
            anyhow::ensure!(
                self.source(starter, home)? == before,
                "child settings of '{}' changed while deleting; retry",
                starter.id
            );
        }
        Ok(())
    }

    fn source(&self, starter: &ResolvedSession, home: &Path) -> anyhow::Result<Option<String>> {
        let refreshed = resolve(
            starter,
            home,
            &self.starters,
            &self.by_id,
            &mut HashMap::new(),
        );
        match refreshed {
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                let choice = SavedChoice::read(starter, home)?;
                if let Some(Ok(inherited)) =
                    self.inherited.get(&starter.path).filter(|_| choice.follows)
                {
                    return Ok(inherited.clone());
                }
                Ok(choice.record)
            }
            result => result,
        }
    }
}

fn settle_child(
    root: &Path,
    home: &Path,
    child: &ResolvedSession,
    source: &anyhow::Result<Option<String>>,
    phase: Phase,
) -> anyhow::Result<()> {
    if !child.path.try_exists()? {
        return Ok(());
    }
    let lease = lease::acquire(root, &child.cwd, &child.id, LeasePurpose::Open).and_then(|lease| {
        lease.hold_alone()?;
        Ok(lease)
    });
    let saved = match SavedChoice::read(child, home) {
        Ok(saved) => saved,
        Err(error) => {
            lease?;
            return Err(error);
        }
    };
    if !saved.follows {
        return Ok(());
    }
    let record = match source {
        Ok(record) => record,
        Err(error) => {
            lease?;
            anyhow::bail!("{error:#}");
        }
    };
    if saved.record.is_none() && record.is_none() {
        return Ok(());
    }
    let expected = record.as_deref().unwrap_or("{}");
    let current = saved.record.as_deref() == Some(expected);
    let lease = match lease {
        Err(error) if is_in_use(&error) && current && saved.is_readable() => return Ok(()),
        other => other?,
    };
    if current {
        return Ok(());
    }
    let session = Session::from_parts_with_lease(
        root,
        child.cwd.clone(),
        child.id.clone(),
        child.path.clone(),
        lease,
    );
    match phase {
        Phase::Check => SavedChoice::check_save(&session, home),
        Phase::Stage => SavedChoice::following(expected.to_owned()).save(&session, home),
    }
}

#[cfg(test)]
#[path = "delete_choices_tests.rs"]
mod tests;
