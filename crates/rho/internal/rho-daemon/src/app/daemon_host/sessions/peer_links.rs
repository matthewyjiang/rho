//! What other sessions hold of a loaded session, and it of them: its inbox,
//! what its turn owes whom, and the questions it holds (see `peer_wake`).
//!
//! A switch to another runtime loads the session again while the sessions it
//! started work on. They point at its links rather than at the load they
//! found, and the reopened session takes the links over, so what they tell or
//! ask at any moment of the switch reaches it once: no turn takes a notice
//! between the two loads. While neither is loaded, [`Moving`] has the links.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};

use rho_protocol as wire;
use rho_sdk::SessionId;

use super::{
    super::jobs::{JobId, UntoldReport},
    held_questions::Kept,
    peer_wake::PeerWake,
    LoadedSession, Sessions,
};
use rho_sessions::app::{
    peer_sessions::{Expectation, PeerInbox, PeerTurnEnd, Receipt},
    session_address::Addressed,
};

/// A session's links to others, for as long as it is loaded, a switch to
/// another runtime included.
pub(super) struct PeerLinks {
    id: SessionId,
    /// `id`, as the questions it holds name it.
    owner: wire::SessionId,
    /// The job of its turns, which a switch keeps.
    job: JobId,
    /// Where notices of the turns this session starts arrive, when its
    /// client asked for daemon turns.
    inbox: Option<PeerInbox>,
    /// What the turn under way owes the session whose call started it, or,
    /// for a session that reports to its starter, what it owes its starter
    /// between turns, once a turn ended without a report.
    owed: Mutex<Option<Owed>>,
    /// What the turn under way of a session that reports to its starter
    /// owes the session whose call started it, when that is not its
    /// starter: the notice of its end, as any session's turn owes the
    /// session that prompted it. Or what a turn owes a second session,
    /// whose message joined it (see `Sessions::owe_for_joined`).
    prompter: Mutex<Option<Owed>>,
    /// The sessions whose messages started or joined the turn under way
    /// through session control: the turn heard from each (see
    /// [`Self::heard_from`]).
    prompted_by: Mutex<Vec<Addressed>>,
    /// The questions this session was given since its last turn ended, by
    /// sessions it started or passed up to it (see `held_questions`).
    held: Mutex<Vec<Holding>>,
}

/// Questions of the session `asking` that a session holds (see
/// [`PeerLinks::hold_questions`]).
struct Holding {
    asking: Weak<LoadedSession>,
    requests: Vec<wire::InputRequestId>,
}

/// A notice the session owes, and the session it goes to (see
/// [`PeerLinks::owed`]).
pub(super) struct Owed {
    notice: Expectation,
    starter: Addressed,
    links: Weak<PeerLinks>,
}

impl Owed {
    /// `notice`, which goes to `starter`, whose links are `links`.
    pub(super) fn new(notice: Expectation, starter: Addressed, links: &Arc<PeerLinks>) -> Self {
        Self {
            notice,
            starter,
            links: Arc::downgrade(links),
        }
    }

    /// The session whose call started the turn.
    pub(super) fn starter(&self) -> &Addressed {
        &self.starter
    }

    /// Tells the starter that the turn ended as `end`; `receipt` runs once
    /// it is delivered.
    pub(super) fn tell_ended(self, name: Option<String>, end: PeerTurnEnd, receipt: Receipt) {
        self.notice.tell_ended(name, end, receipt);
    }

    /// Tells the starter that the session stopped without a report, its last
    /// turn having answered with `answer`; `receipt` runs once it is
    /// delivered.
    pub(super) fn tell_unreported(self, name: Option<String>, answer: String, receipt: Receipt) {
        self.notice.tell_unreported(name, answer, receipt);
    }

    /// Tells the starter the report `untold`; `receipt` runs once it is
    /// delivered.
    pub(super) fn tell_report(&self, untold: UntoldReport, receipt: Receipt) {
        self.notice
            .tell_report(untold.title, untold.report, receipt);
    }

    /// Tells the starter of the questions `asked`, each a request and what
    /// it asks, naming the asking session `name`.
    pub(super) fn tell_questions(
        &self,
        name: Option<String>,
        asked: Vec<(wire::InputRequestId, String)>,
    ) {
        for (request, ask) in asked {
            self.notice.tell_waiting(name.clone(), request, ask);
        }
    }

    /// Notes that `asking` told the starter of its questions `requests`,
    /// which move on once a turn of the starter ends (see
    /// `held_questions`).
    pub(super) fn note_told(
        &self,
        asking: &Arc<LoadedSession>,
        requests: impl IntoIterator<Item = wire::InputRequestId>,
    ) {
        if let Some(starter) = self.links.upgrade() {
            starter.hold_questions(asking, requests);
        }
    }

    /// The starter's links, while it is loaded.
    pub(super) fn links(&self) -> Option<Arc<PeerLinks>> {
        self.links.upgrade()
    }

    /// Whether the starter is still there to hear it. One that could not
    /// open again on another runtime, or moved to one that hears of no
    /// session, is not.
    pub(super) fn is_heard(&self) -> bool {
        self.links.strong_count() > 0
    }

    /// Whether it goes to the load that has `links`.
    pub(super) fn goes_to(&self, links: &Arc<PeerLinks>) -> bool {
        self.links.ptr_eq(&Arc::downgrade(links))
    }
}

impl PeerLinks {
    /// For session `id`, whose turns `job` records, which hears of the turns
    /// it starts in `inbox`, when the daemon wakes it for them.
    pub(super) fn new(id: &SessionId, job: &JobId, inbox: Option<PeerInbox>) -> Arc<Self> {
        Arc::new(Self {
            id: id.clone(),
            owner: wire::SessionId::new(id.as_str()),
            job: job.clone(),
            inbox,
            owed: Mutex::new(None),
            prompter: Mutex::new(None),
            prompted_by: Mutex::new(Vec::new()),
            held: Mutex::new(Vec::new()),
        })
    }

    /// The session these are of, as the questions it holds name it.
    pub(super) fn owner(&self) -> &wire::SessionId {
        &self.owner
    }

    /// Whether they are session `id`'s.
    pub(super) fn is_of(&self, id: &SessionId) -> bool {
        self.id == *id
    }

    /// How the daemon names the session.
    pub(super) fn address(&self) -> Addressed {
        Addressed::Here(self.id.clone())
    }

    /// The job of the session's turns.
    pub(super) fn job(&self) -> &JobId {
        &self.job
    }

    fn held(&self) -> MutexGuard<'_, Vec<Holding>> {
        // Only ever pushed to, extended, or taken whole.
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that this session holds the questions `requests` of `asking`.
    pub(super) fn hold_questions(
        &self,
        asking: &Arc<LoadedSession>,
        requests: impl IntoIterator<Item = wire::InputRequestId>,
    ) {
        let mut held = self.held();
        let asking = Arc::downgrade(asking);
        match held.iter_mut().find(|held| held.asking.ptr_eq(&asking)) {
            Some(holding) => holding.requests.extend(requests),
            None => held.push(Holding {
                asking,
                requests: requests.into_iter().collect(),
            }),
        }
    }

    /// The questions this session holds, of sessions still loaded, which
    /// it holds no more of: a turn of this session ended (see
    /// `held_questions`).
    pub(super) fn take_held_questions(
        &self,
    ) -> Vec<(Arc<LoadedSession>, Vec<wire::InputRequestId>)> {
        std::mem::take(&mut *self.held())
            .into_iter()
            .filter_map(|held| Some((held.asking.upgrade()?, held.requests)))
            .collect()
    }

    pub(super) fn inbox(&self) -> Option<&PeerInbox> {
        self.inbox.as_ref()
    }

    /// What the session owes its starter, if anything (see [`Owed`]). Hold
    /// it while telling the starter, so the turn cannot stop owing it in
    /// between.
    pub(super) fn owed(&self) -> MutexGuard<'_, Option<Owed>> {
        // Only ever replaced or taken whole.
        self.owed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the turn under way owes a second session (see the field).
    pub(super) fn prompter(&self) -> MutexGuard<'_, Option<Owed>> {
        // Only ever replaced or taken whole.
        self.prompter.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn prompted_by(&self) -> MutexGuard<'_, Vec<Addressed>> {
        // Only ever cleared or pushed to.
        self.prompted_by
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// A turn of the session began: it has heard from nobody yet. Call
    /// under the turn lock, as the turn starts.
    pub(super) fn turn_began(&self) {
        self.prompted_by().clear();
        if let Some(inbox) = &self.inbox {
            inbox.turn_began();
        }
    }

    /// A message of session `session` started the turn under way or joined
    /// it. Call under the turn lock, after [`Self::turn_began`].
    pub(super) fn heard_message_from(&self, session: Addressed) {
        let mut heard = self.prompted_by();
        if !heard.contains(&session) {
            heard.push(session);
        }
    }

    /// Whether the turn under way heard from `session`: its message started
    /// or joined the turn, or a boundary of the turn offered or delivered
    /// its notice. A prompt the turn sends `session` then replies to it (see
    /// `peer_hops`).
    pub(super) fn heard_from(&self, session: &Addressed) -> bool {
        self.prompted_by().contains(session)
            || self
                .inbox
                .as_ref()
                .is_some_and(|inbox| inbox.heard_from(session))
    }

    /// The turn under way owes nothing: it ended before it began, and its
    /// prompt's answer reports that end. Call under the turn lock.
    pub(super) fn forget(&self) {
        *self.owed() = None;
        *self.prompter() = None;
    }

    /// Whether the session, between turns, still owes its starter word of
    /// its work, which keeps it loaded until it tells it (see
    /// `PeerWake::tell_stopped`).
    pub(super) fn owes_word(&self) -> bool {
        self.owed().is_some()
    }
}

/// The links of the sessions a switch to another runtime is loading again.
#[derive(Default)]
pub(super) struct Moving(Mutex<HashMap<SessionId, Arc<PeerLinks>>>);

/// Keeps a session's links in [`Moving`] until dropped.
pub(super) struct Move<'a> {
    moving: &'a Moving,
    id: SessionId,
}

impl Moving {
    fn lock(&self) -> MutexGuard<'_, HashMap<SessionId, Arc<PeerLinks>>> {
        // Only inserted into and removed from whole.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Has `links` found while their session is unloaded. Call before it is
    /// unloaded, and keep the answer until the switch has loaded it again or
    /// failed to.
    pub(super) fn begin(&self, links: &Arc<PeerLinks>) -> Move<'_> {
        self.lock().insert(links.id.clone(), Arc::clone(links));
        Move {
            moving: self,
            id: links.id.clone(),
        }
    }

    /// The links of session `id`, if a switch is loading it again.
    pub(super) fn links(&self, id: &SessionId) -> Option<Arc<PeerLinks>> {
        self.lock().get(id).cloned()
    }

    /// The links of every session a switch is loading again.
    pub(super) fn all(&self) -> Vec<Arc<PeerLinks>> {
        self.lock().values().cloned().collect()
    }

    /// Has `wake`, of session `id` that is about to be added, take over the
    /// links a switch kept for it; whether it did. An engine that hears of
    /// no session takes none. Call under the `loaded` lock.
    pub(super) fn take_over(&self, id: &SessionId, wake: &mut PeerWake) -> bool {
        let links = self.links(id).filter(|_| wake.links.inbox().is_some());
        let taken = links.is_some();
        if let Some(links) = links {
            wake.links = links;
        }
        taken
    }
}

impl Drop for Move<'_> {
    fn drop(&mut self) {
        // Dropped once the lock is free: the last of them moves questions.
        let _links = self.moving.lock().remove(&self.id);
    }
}

impl Sessions {
    /// The links of the session `session` names, if it is one of this
    /// daemon's and loaded, or a switch is loading it again. Takes `loaded`,
    /// so not for a caller holding it.
    pub(super) fn links_at(&self, session: &Addressed) -> Option<Arc<PeerLinks>> {
        let id = session.local()?;
        let loaded = self.loaded();
        // Under the lock: it is in one of the two at any moment.
        match loaded.get(id) {
            Some(loaded) => Some(Arc::clone(&loaded.peer_wake.links)),
            None => self.moving.links(id),
        }
    }
}

impl Drop for PeerLinks {
    /// A holder that is gone answers nothing: each question it holds is the
    /// person's.
    fn drop(&mut self) {
        for (asking, requests) in self.take_held_questions() {
            asking.give_held(
                &requests,
                Some(&self.owner),
                /*to*/ None,
                Kept::InMemory,
            );
        }
    }
}
