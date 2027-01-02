//! What `/pr` lists over a tree of sessions, and in which order: open pull
//! requests by how much they press, other drafts folded into one row, and
//! those that ended folded by workstream.
//!
//! Pure. Rho UI's panel goes by the same rules.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
};

use rho_protocol::{
    PullRequestId, PullRequestLinkOrigin, PullRequestMergeable, PullRequestRollup,
    PullRequestState, PullRequestSummary, PullRequestTrouble, SessionId, SessionPullRequests,
};

use super::{
    super::pull_requests::is_ready,
    listed::{listed, Listed},
    tree::Tree,
};

/// How much a pull request presses, most first, and what its row says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    Failing,
    /// It conflicts with its base.
    Conflicts,
    FailingDraft,
    /// Nothing stands against merging it.
    Ready,
    /// Its checks passed, and something is missing or not known yet.
    Passed,
    /// Open, and no checks say anything.
    Open,
    Running,
    /// A draft whose checks don't fail, whatever else they say.
    Draft,
    /// It could not be read.
    Unread,
    Loading,
    Merged,
    Closed,
}

impl Rank {
    fn of(summary: Option<&PullRequestSummary>, trouble: Option<&PullRequestTrouble>) -> Self {
        use PullRequestRollup::{Failing, Passing, Pending};
        let Some(summary) = summary else {
            return if trouble.is_some() {
                Self::Unread
            } else {
                Self::Loading
            };
        };
        let ready = summary
            .mergeable
            .zip(summary.review)
            .is_some_and(|(merges, review)| is_ready(summary, merges, review));
        match (summary.state, summary.rollup) {
            (PullRequestState::Merged, _) => Self::Merged,
            (PullRequestState::Closed, _) => Self::Closed,
            (PullRequestState::Open, Failing) => Self::Failing,
            (PullRequestState::Open, _)
                if summary.mergeable == Some(PullRequestMergeable::Conflicting) =>
            {
                Self::Conflicts
            }
            (PullRequestState::Open, _) if ready => Self::Ready,
            (PullRequestState::Open, Passing) => Self::Passed,
            (PullRequestState::Open, Pending) => Self::Running,
            (PullRequestState::Open, _) => Self::Open,
            (PullRequestState::Draft, Failing) => Self::FailingDraft,
            (PullRequestState::Draft, _) => Self::Draft,
            // `Unknown`, or a state a newer daemon sends.
            _ => Self::Unread,
        }
    }

    fn ended(self) -> bool {
        matches!(self, Self::Merged | Self::Closed)
    }
}

/// One pull request of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Listing {
    pub(super) id: PullRequestId,
    pub(super) title: String,
    pub(super) rank: Rank,
    /// The session it shows under, as an index into [`Tree::members`].
    pub(super) owner: usize,
}

/// What a row is, and what stays selected as the list changes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::tui) enum Key {
    PullRequest(PullRequestId),
    /// The drafts that don't press.
    Drafts,
    /// The ended ones of a workstream, by its session.
    Ended(SessionId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Row {
    PullRequest(Listing),
    Drafts {
        count: usize,
        open: bool,
    },
    Ended {
        session: SessionId,
        /// Whose, as an index into [`Tree::members`]; none where they are
        /// not kept apart by workstream.
        stream: Option<usize>,
        merged: usize,
        closed: usize,
        open: bool,
    },
}

impl Row {
    pub(super) fn key(&self) -> Key {
        match self {
            Self::PullRequest(listing) => Key::PullRequest(listing.id.clone()),
            Self::Drafts { .. } => Key::Drafts,
            Self::Ended { session, .. } => Key::Ended(session.clone()),
        }
    }
}

/// How strongly a session claims a pull request several have, the strongest
/// greatest: one it has checked out, then by depth, then by who linked it first.
type Claim = (bool, usize, Reverse<u64>);

/// Every pull request of `tree`, once: under the session whose branch it is,
/// else the one deepest in the tree, else the one that linked it first. It
/// stands as the newest read any session has says.
pub(super) fn gather(tree: &Tree, sets: &HashMap<SessionId, SessionPullRequests>) -> Vec<Listing> {
    let mut at: HashMap<&PullRequestId, usize> = HashMap::new();
    let mut found: Vec<(Claim, usize, Listed<'_>)> = Vec::new();
    for (owner, member) in tree.members.iter().enumerate() {
        let Some(set) = sets.get(&member.session) else {
            continue;
        };
        for one in listed(set) {
            let by_branch = one
                .link
                .is_some_and(|link| link.origin == PullRequestLinkOrigin::Branch);
            let since = one.link.map_or(u64::MAX, |link| link.linked_at);
            let claim = (
                one.checkout.is_some() || by_branch,
                member.depth,
                Reverse(since),
            );
            let ix = *at.entry(one.id).or_insert(found.len());
            let Some((kept_claim, kept_owner, kept)) = found.get_mut(ix) else {
                found.push((claim, owner, one));
                continue;
            };
            // None is older than any.
            let newer = one.summary.map(|summary| &summary.updated_at)
                > kept.summary.map(|summary| &summary.updated_at);
            if newer {
                kept.summary = one.summary;
            }
            if claim > *kept_claim {
                (*kept_claim, *kept_owner) = (claim, owner);
            }
        }
    }
    found
        .into_iter()
        .map(|(_, owner, one)| Listing {
            id: one.id.clone(),
            title: one
                .summary
                .map(|summary| summary.title.clone())
                .unwrap_or_default(),
            rank: Rank::of(one.summary, one.trouble),
            owner,
        })
        .collect()
}

/// Whose fold `listing` is in once it ended, as an index into
/// [`Tree::members`]. By workstream only where there are any: else each of
/// an orchestrator's workers would be a row with one pull request.
fn ended_under(tree: &Tree, listing: &Listing) -> usize {
    let stream = tree.members[listing.owner].stream;
    stream.filter(|_| tree.has_streams()).unwrap_or(0)
}

/// The row that folds `listing` away; none for one that always shows.
pub(super) fn fold_of(tree: &Tree, listing: &Listing) -> Option<Key> {
    if listing.rank == Rank::Draft {
        return Some(Key::Drafts);
    }
    let ended = listing.rank.ended();
    ended.then(|| Key::Ended(tree.members[ended_under(tree, listing)].session.clone()))
}

/// The rows over `listings`, `open` ones among the folded opened.
pub(super) fn rows(tree: &Tree, mut listings: Vec<Listing>, open: &HashSet<Key>) -> Vec<Row> {
    // Stable, so those that press as much stay by workstream.
    listings.sort_by_key(|listing| listing.rank);
    let (ended, live): (Vec<_>, Vec<_>) = listings
        .into_iter()
        .partition(|listing| listing.rank.ended());
    let (drafts, pressing): (Vec<_>, Vec<_>) = live
        .into_iter()
        .partition(|listing| listing.rank == Rank::Draft);
    let mut rows: Vec<Row> = pressing.into_iter().map(Row::PullRequest).collect();
    if !drafts.is_empty() {
        let opened = open.contains(&Key::Drafts);
        rows.push(Row::Drafts {
            count: drafts.len(),
            open: opened,
        });
        if opened {
            rows.extend(drafts.into_iter().map(Row::PullRequest));
        }
    }
    let by_stream = tree.has_streams();
    let mut streams: Vec<(usize, Vec<Listing>)> = Vec::new();
    for listing in ended {
        let stream = ended_under(tree, &listing);
        match streams.iter_mut().find(|(known, _)| *known == stream) {
            Some((_, listings)) => listings.push(listing),
            None => streams.push((stream, vec![listing])),
        }
    }
    streams.sort_by_key(|(stream, _)| *stream);
    for (stream, listings) in streams {
        let session = tree.members[stream].session.clone();
        let opened = open.contains(&Key::Ended(session.clone()));
        let merged = listings
            .iter()
            .filter(|listing| listing.rank == Rank::Merged)
            .count();
        rows.push(Row::Ended {
            session,
            stream: by_stream.then_some(stream),
            merged,
            closed: listings.len() - merged,
            open: opened,
        });
        if opened {
            rows.extend(listings.into_iter().map(Row::PullRequest));
        }
    }
    rows
}

/// How rows name a pull request: as short as is still clear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Naming {
    Number,
    Repository,
    Full,
}

impl Naming {
    pub(super) fn of(listings: &[Listing]) -> Self {
        let repositories: HashSet<_> = listings
            .iter()
            .map(|Listing { id, .. }| (&id.host, &id.owner, &id.name))
            .collect();
        let names: HashSet<_> = repositories.iter().map(|(_, _, name)| name).collect();
        match repositories.len() {
            0 | 1 => Self::Number,
            all if all == names.len() => Self::Repository,
            _ => Self::Full,
        }
    }

    pub(super) fn name(self, id: &PullRequestId) -> String {
        match self {
            Self::Number => format!("#{}", id.number),
            Self::Repository => format!("{} #{}", id.name, id.number),
            Self::Full => format!("{}/{} #{}", id.owner, id.name, id.number),
        }
    }
}

#[cfg(test)]
#[path = "rows_tests.rs"]
mod tests;
