//! What holds a session between turns: its queued settings changes or its
//! delete, marked on its turn lock so no request holds the lock across its
//! awaits.

use std::{num::NonZeroUsize, sync::Arc};

use rho_protocol::RpcError;

use super::{
    errors::{being_deleted, switching},
    LoadedSession, TurnSlot,
};

/// What holds a session: its queued settings changes or its delete, which
/// exclude each other. The turn lock is a std mutex no request holds across
/// its awaits, so a request marks its hold in [`TurnSlot::hold`] instead of
/// holding the lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hold {
    /// `queued` changes to the session's settings are queued on its runtime
    /// or applying (see [`super::configure`]). A prompt still starts a
    /// turn, which queues on the runtime behind them, unless one of them
    /// is a `switch`.
    Configuring {
        queued: NonZeroUsize,
        /// Where the one of them that moves the session to another runtime,
        /// if one does, has got to.
        switch: Option<Switch>,
    },
    /// A delete is unloading the session to delete its files; no turn
    /// starts and no change queues meanwhile.
    Deleting,
}

/// Where a switch to another runtime, which unloads the session, has got
/// to. No prompt or change queues behind one, since none would reach the
/// reopened session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Switch {
    /// Waiting for the session's runtime: a turn the daemon starts, for a
    /// result or one a restart cut short, still queues, and the switch,
    /// once it has the runtime, refuses to move past it.
    Queued,
    /// It has the runtime and found no turn behind it: no turn starts,
    /// what the daemon would start waiting for the reopened session.
    UnderWay,
}

impl Hold {
    /// `Ok` when a person's prompt may start a turn on a session `hold`
    /// holds, if anything does.
    pub(super) fn admits_prompt(hold: Option<Self>) -> Result<(), RpcError> {
        match hold {
            None | Some(Self::Configuring { switch: None, .. }) => Ok(()),
            Some(Self::Configuring {
                switch: Some(_), ..
            }) => Err(switching()),
            Some(Self::Deleting) => Err(being_deleted()),
        }
    }

    /// `Ok` when any turn, a person's or the daemon's, may start on a
    /// session `hold` holds, if anything does.
    pub(super) fn admits_turn(hold: Option<Self>) -> Result<(), RpcError> {
        match hold {
            None
            | Some(Self::Configuring {
                switch: None | Some(Switch::Queued),
                ..
            }) => Ok(()),
            Some(Self::Configuring {
                switch: Some(Switch::UnderWay),
                ..
            }) => Err(switching()),
            Some(Self::Deleting) => Err(being_deleted()),
        }
    }
}

/// A request's part of a session's [`Hold`], freed when dropped, whether
/// the request finished, failed, or was dropped.
pub(super) struct Held {
    session: Arc<LoadedSession>,
    /// Whether it is the change that set [`Hold::Configuring`]'s `switch`.
    switch: bool,
}

impl Held {
    /// Counts one more change queued on `session`, refused while a delete
    /// holds it or a switch to another runtime is queued. `turn` is
    /// `session`'s turn lock, held.
    pub(super) fn change(
        session: &Arc<LoadedSession>,
        turn: &mut TurnSlot,
    ) -> Result<Self, RpcError> {
        Self::counted(session, turn, /*switch*/ false)
    }

    /// [`Self::change`] for a change that moves `session` to another
    /// runtime, after which no prompt or change queues until it is dropped.
    pub(super) fn switch(
        session: &Arc<LoadedSession>,
        turn: &mut TurnSlot,
    ) -> Result<Self, RpcError> {
        Self::counted(session, turn, /*switch*/ true)
    }

    fn counted(
        session: &Arc<LoadedSession>,
        turn: &mut TurnSlot,
        switch: bool,
    ) -> Result<Self, RpcError> {
        let queued = match turn.hold {
            None => NonZeroUsize::MIN,
            Some(Hold::Configuring {
                queued,
                switch: None,
            }) => queued
                .checked_add(1)
                .expect("each queued change is a request in flight"),
            Some(Hold::Configuring {
                switch: Some(_), ..
            }) => return Err(switching()),
            Some(Hold::Deleting) => return Err(being_deleted()),
        };
        turn.hold = Some(Hold::Configuring {
            queued,
            switch: switch.then_some(Switch::Queued),
        });
        Ok(Self {
            session: Arc::clone(session),
            switch,
        })
    }

    /// Marks the switch this holds for under way, once it has the
    /// session's runtime: no turn starts from now on. `turn` is the
    /// session's turn lock, held. Only a switch's hold gets under way.
    pub(super) fn switch_under_way(&self, turn: &mut TurnSlot) {
        debug_assert!(self.switch, "only a switch's hold is under way");
        if let (true, Some(Hold::Configuring { switch, .. })) = (self.switch, &mut turn.hold) {
            *switch = Some(Switch::UnderWay);
        }
    }

    /// Holds `session` for its delete. `turn` is `session`'s turn lock,
    /// held, with nothing holding the session.
    pub(super) fn delete(session: &Arc<LoadedSession>, turn: &mut TurnSlot) -> Self {
        debug_assert_eq!(turn.hold, None, "a delete holds only a free session");
        turn.hold = Some(Hold::Deleting);
        Self {
            session: Arc::clone(session),
            switch: false,
        }
    }
}

impl Drop for Held {
    /// Takes the session's turn lock, a std mutex: never drop a `Held`
    /// while holding that lock's guard, which would deadlock.
    fn drop(&mut self) {
        let mut turn = self.session.turn();
        // Changes and a delete exclude each other, so the hold in place is
        // the kind this one is part of; only the switch sets `switch`.
        let (hold, refused_turns) = match turn.hold {
            Some(Hold::Configuring { queued, switch }) => (
                NonZeroUsize::new(queued.get() - 1).map(|queued| Hold::Configuring {
                    queued,
                    switch: switch.filter(|_| !self.switch),
                }),
                self.switch && switch == Some(Switch::UnderWay),
            ),
            Some(Hold::Deleting) | None => (None, false),
        };
        turn.hold = hold;
        drop(turn);
        // A switch under way refused the turns that deliver results, so
        // they are looked for again: on the session, which stays on Rho's
        // loop, when the switch was refused or failed; the evicted session
        // of one that moved it starts none.
        if let (true, Some(wake)) = (refused_turns, &self.session.idle_wake) {
            wake.look_again();
        }
        self.session.look_at_queue();
    }
}

#[cfg(test)]
#[path = "hold_tests.rs"]
mod tests;
