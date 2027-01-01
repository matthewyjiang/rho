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
        /// Whether one of them moves the session to another runtime, which
        /// unloads it. No turn starts and no change queues behind that one,
        /// since none would reach the reopened session; what comes meanwhile
        /// waits for it.
        switch: bool,
    },
    /// A starter is putting an idle session away. No turn may start until
    /// the mark has its timestamp.
    Marking,
    /// A delete is unloading the session to delete its files; no turn
    /// starts and no change queues meanwhile.
    Deleting,
}

impl Hold {
    /// `Ok` when a turn, a prompt's or the daemon's, may start on a session
    /// `hold` holds, if anything does.
    pub(super) fn admits_turn(hold: Option<Self>) -> Result<(), RpcError> {
        match hold {
            None | Some(Self::Configuring { switch: false, .. }) => Ok(()),
            Some(Self::Configuring { switch: true, .. }) => Err(switching()),
            Some(Self::Marking) => Err(marking()),
            Some(Self::Deleting) => Err(being_deleted()),
        }
    }
}

pub(super) fn marking() -> RpcError {
    RpcError::new(
        rho_protocol::ErrorCode::SessionBusy,
        "the session is being marked done; try again",
    )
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
    /// runtime: no turn starts and no change queues until it is dropped.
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
                switch: false,
            }) => queued
                .checked_add(1)
                .expect("each queued change is a request in flight"),
            Some(Hold::Configuring { switch: true, .. }) => return Err(switching()),
            Some(Hold::Marking) => return Err(marking()),
            Some(Hold::Deleting) => return Err(being_deleted()),
        };
        turn.hold = Some(Hold::Configuring { queued, switch });
        Ok(Self {
            session: Arc::clone(session),
            switch,
        })
    }

    pub(super) fn mark(session: &Arc<LoadedSession>) -> Result<Self, RpcError> {
        let mut turn = session.turn();
        if turn.hold.is_some() {
            return Err(RpcError::new(
                rho_protocol::ErrorCode::SessionBusy,
                "the session is changing; try again",
            ));
        }
        turn.hold = Some(Hold::Marking);
        Ok(Self {
            session: Arc::clone(session),
            switch: false,
        })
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
        let wake = self.switch || turn.hold == Some(Hold::Marking);
        let hold = match turn.hold {
            Some(Hold::Configuring { queued, switch }) => {
                NonZeroUsize::new(queued.get() - 1).map(|queued| Hold::Configuring {
                    queued,
                    switch: switch && !self.switch,
                })
            }
            Some(Hold::Marking | Hold::Deleting) | None => None,
        };
        turn.hold = hold;
        drop(turn);
        // A switch refused the turns that deliver results, so they are looked
        // for again: on the session, which stays on Rho's loop, when the
        // switch was refused or failed; the evicted session of one that moved
        // it starts none.
        if let (true, Some(wake)) = (wake, &self.session.idle_wake) {
            wake.look_again();
        }
        self.session.look_at_queue();
    }
}

#[cfg(test)]
#[path = "hold_tests.rs"]
mod tests;
