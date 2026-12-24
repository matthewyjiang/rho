//! What clients look at: a lease on each session a client lists, and on
//! each target it shows. A lease is a time it lasts until, compared with
//! `now`; nothing sweeps them, and a client never releases one. It only
//! adds reads: with no lease, the poller reads watched pull requests, and
//! linked ones that have not ended at its own slower cadence.
//!
//! In memory only, and keyed by session with no client identity: two
//! clients on one session share its leases. An entry outlives its leases,
//! keeping the checkout last resolved, until its session is forgotten.

use std::{
    collections::{hash_map, HashMap},
    path::PathBuf,
    time::Duration,
};

use rho_sdk::SessionId;

use super::{
    checkout::Checkout,
    model::PrId,
    poller::{LINKED_POLL, WATCH_POLL},
};

/// How often a pull request on a client's screen is read.
///
/// Receipt: rho-ui's own `POLL` (rho-ui `pull_requests.rs:32-35`), one
/// point a poll: 120 points an hour of GitHub's 5,000.
pub(crate) const SHOWN_POLL: Duration = Duration::from_secs(30);

/// How often the pull requests of a session a client lists are read.
///
/// Receipt: rho-ui's own `INDEX_POLL` (rho-ui `pull_requests.rs:37-41`),
/// 12 reads an hour per host, every listed session in one query. On
/// 2026-12-23, 100 links cost 1 point and 100 branches 6
/// (`gh_query::SUMMARIES_PER_QUERY`): 12 and 72 points an hour.
pub(crate) const LISTED_POLL: Duration = Duration::from_secs(300);

/// A lease lasts this many periods of its cadence. Chosen: one late or
/// lost renewal does not stop the reads, and a client that left costs at
/// most two more.
const LEASE_PERIODS: u32 = 2;

/// How long a client's look at one target keeps its reads going.
const SHOWN_LEASE: Duration = SHOWN_POLL.saturating_mul(LEASE_PERIODS);

/// How long a client's list of a session keeps its reads going.
pub(crate) const LISTED_LEASE: Duration = LISTED_POLL.saturating_mul(LEASE_PERIODS);

/// A target is due this long before its period ends, so a read that took a
/// few seconds does not push it to the next tick. Chosen: half the fastest
/// tick ([`SHOWN_POLL`]); the slowest read measured took 6.2 s
/// (`gh_query::DETAILS_PER_QUERY`). A watched PR is then read every 45 to
/// 75 s rather than every 60.
pub(super) const DUE_SLACK: Duration = Duration::from_secs(15);

/// How often a target is read, fastest first: the fastest of a target's
/// cadences is its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Cadence {
    /// On a client's screen: [`SHOWN_POLL`].
    Shown,
    /// Watched for a session's agent: [`WATCH_POLL`].
    Watched,
    /// In a client's list of sessions: [`LISTED_POLL`].
    Listed,
    /// Linked to a session and not ended, with no one asking:
    /// [`LINKED_POLL`].
    Linked,
}

impl Cadence {
    pub(super) fn period(self) -> Duration {
        match self {
            Self::Shown => SHOWN_POLL,
            Self::Watched => WATCH_POLL,
            Self::Listed => LISTED_POLL,
            Self::Linked => LINKED_POLL,
        }
    }

    /// Whether a target last asked at `asked_at` is due at `now` (both unix
    /// milliseconds): never asked, or asked a period ago, less
    /// [`DUE_SLACK`].
    pub(super) fn due(self, asked_at: Option<u64>, now: u64) -> bool {
        asked_at.is_none_or(|at| {
            now.saturating_add(millis(DUE_SLACK)) >= at.saturating_add(millis(self.period()))
        })
    }
}

/// What a client shows of one session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Shown {
    /// The pull request of the branch its workspace has checked out.
    Branch,
    /// A pull request linked to it.
    Linked(PrId),
    /// The pull request of the branch of the repository at this folder,
    /// one its workspace holds ([`Checkout::Repos`]).
    Repo(PathBuf),
}

impl Shown {
    /// The checkout in `checkout` whose pull request this shows; `None` for
    /// a linked one, or with nothing to look up, such as one of a repository
    /// on no served host.
    pub(super) fn of<'a>(&self, checkout: &'a Checkout) -> Option<&'a Checkout> {
        let shown = match self {
            Self::Branch => Some(checkout),
            Self::Repo(folder) => checkout.repo(folder),
            Self::Linked(_) => None,
        };
        shown.filter(|checkout| checkout.branch().is_some())
    }
}

/// Whether a lease was taken anew. A renewal changes nothing the poller
/// reads, so only a new lease wakes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lease {
    /// No live lease of its kind was there, or the checkout changed.
    New,
    Renewed,
}

/// Every session a client has listed or shown since the daemon started.
#[derive(Debug, Default)]
pub(super) struct Interest {
    sessions: HashMap<SessionId, SessionInterest>,
}

/// What clients look at of one session.
#[derive(Debug)]
pub(super) struct SessionInterest {
    /// Until when a client lists the session, in unix milliseconds; 0 for
    /// never.
    listed_until: u64,
    /// Each target on a client's screen, and until when, in unix
    /// milliseconds; those run out are dropped when the next is shown.
    shown: Vec<(Shown, u64)>,
    /// What its workspace had checked out when a client last listed or
    /// showed it, less its commit once the host's adapter said it goes by
    /// branch.
    checkout: Checkout,
    /// The last of those whose search was not cut short
    /// ([`Checkout::cut_short`]), which `checkout` may miss branches of.
    whole: Checkout,
}

impl SessionInterest {
    /// What its workspace had checked out at the last list or show.
    pub(super) fn checkout(&self) -> &Checkout {
        &self.checkout
    }

    /// The checkout whose pull request `shown` shows, of those
    /// [`Self::remembered`]; `None` for a linked one, or with nothing to
    /// look up.
    pub(super) fn shown_checkout(&self, shown: &Shown) -> Option<&Checkout> {
        self.known().find_map(|checkout| shown.of(checkout))
    }

    /// Its checkout, and the last whole one while that is cut short.
    fn known(&self) -> impl Iterator<Item = &Checkout> + '_ {
        let whole = self.checkout.cut_short().then_some(&self.whole);
        std::iter::once(&self.checkout).chain(whole)
    }

    /// Each checkout that is looked up, of those [`Self::remembered`], with
    /// the target that shows it: the workspace's own, or each of the
    /// repositories it holds.
    pub(super) fn looked_up(&self) -> impl Iterator<Item = (Shown, &Checkout)> + '_ {
        self.known().flat_map(|checkout| match checkout {
            Checkout::Repos { repos, .. } => repos
                .iter()
                .map(|repo| (Shown::Repo(repo.folder.clone()), &repo.checkout))
                .collect(),
            Checkout::NotGit
            | Checkout::Detached { .. }
            | Checkout::NoForge { .. }
            | Checkout::DefaultBranch { .. }
            | Checkout::Branch { .. } => vec![(Shown::Branch, checkout)],
        })
    }

    /// Every checkout whose last lookup is still this session's: its own, or
    /// those of the repositories its workspace holds, and, while a disk that
    /// stopped answering cuts the search of that short, those it had
    /// before, which it most likely still has.
    pub(super) fn remembered(&self) -> impl Iterator<Item = &Checkout> + '_ {
        self.looked_up().map(|(_, checkout)| checkout)
    }

    /// The targets a client shows at `now`.
    pub(super) fn shown(&self, now: u64) -> impl Iterator<Item = &Shown> + '_ {
        self.shown
            .iter()
            .filter(move |(_, until)| *until > now)
            .map(|(shown, _)| shown)
    }
}

impl Interest {
    /// A client lists `session`, whose workspace has `checkout`, at `now`
    /// (unix milliseconds).
    pub(super) fn list(&mut self, session: &SessionId, checkout: Checkout, now: u64) -> Lease {
        let (entry, moved) = self.keep(session, checkout);
        let live = entry.listed_until > now;
        entry.listed_until = now.saturating_add(millis(LISTED_LEASE));
        if live && !moved {
            Lease::Renewed
        } else {
            Lease::New
        }
    }

    /// A client shows `what` of `session`, whose workspace has `checkout`,
    /// at `now` (unix milliseconds).
    pub(super) fn show(
        &mut self,
        session: &SessionId,
        checkout: Checkout,
        what: Shown,
        now: u64,
    ) -> Lease {
        let (entry, moved) = self.keep(session, checkout);
        let lasts_until = now.saturating_add(millis(SHOWN_LEASE));
        entry.shown.retain(|(_, until)| *until > now);
        let live = match entry.shown.iter().position(|(shown, _)| *shown == what) {
            Some(ix) => {
                entry.shown[ix].1 = lasts_until;
                true
            }
            None => {
                entry.shown.push((what, lasts_until));
                false
            }
        };
        if live && !moved {
            Lease::Renewed
        } else {
            Lease::New
        }
    }

    /// The fastest cadence a live lease on `session` gives `target` at
    /// `now`: shown when a client shows it, else listed when a client lists
    /// the session.
    pub(super) fn cadence(&self, session: &SessionId, target: &Shown, now: u64) -> Option<Cadence> {
        let entry = self.sessions.get(session)?;
        if entry.shown(now).any(|shown| shown == target) {
            return Some(Cadence::Shown);
        }
        (entry.listed_until > now).then_some(Cadence::Listed)
    }

    /// Whether any lease on `session` lives at `now`.
    pub(super) fn leased(&self, session: &SessionId, now: u64) -> bool {
        self.sessions
            .get(session)
            .is_some_and(|entry| entry.listed_until > now || entry.shown(now).next().is_some())
    }

    /// Whether a client shows anything at `now`.
    pub(super) fn shows_any(&self, now: u64) -> bool {
        self.sessions
            .values()
            .any(|entry| entry.shown(now).next().is_some())
    }

    /// `session`'s entry; `None` when no client listed or showed it since
    /// the daemon started, or since it was forgotten.
    pub(super) fn session(&self, session: &SessionId) -> Option<&SessionInterest> {
        self.sessions.get(session)
    }

    pub(super) fn sessions(&self) -> impl Iterator<Item = (&SessionId, &SessionInterest)> + '_ {
        self.sessions.iter()
    }

    /// `host`'s adapter said it goes by branch: every checkout kept to look
    /// up by commit on it drops the commit ([`Checkout::go_by_branch`]).
    pub(super) fn go_by_branch(&mut self, host: &str) {
        for interest in self.sessions.values_mut() {
            interest.checkout.go_by_branch(host);
            interest.whole.go_by_branch(host);
        }
    }

    /// `session` was deleted.
    pub(super) fn forget(&mut self, session: &SessionId) {
        self.sessions.remove(session);
    }

    /// `session`'s entry, made with no lease when it has none, keeping
    /// `checkout`; and whether that differs from the checkout it kept.
    fn keep(&mut self, session: &SessionId, checkout: Checkout) -> (&mut SessionInterest, bool) {
        match self.sessions.entry(session.clone()) {
            hash_map::Entry::Occupied(entry) => {
                let entry = entry.into_mut();
                let moved = entry.checkout != checkout;
                if !checkout.cut_short() {
                    entry.whole = checkout.clone();
                }
                entry.checkout = checkout;
                (entry, moved)
            }
            hash_map::Entry::Vacant(entry) => {
                let entry = entry.insert(SessionInterest {
                    listed_until: 0,
                    shown: Vec::new(),
                    whole: checkout.clone(),
                    checkout,
                });
                (entry, true)
            }
        }
    }
}

pub(super) fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
