//! Keeping settings the same on a person's machines, from this machine's
//! side: what `rho machines sync` and the terminal's screens share, apart
//! from printing and asking.
//!
//! - [`View`] is one reading of it: who syncs, and how each setting stands
//!   here ([`Standing`]).
//! - [`set_up`] turns syncing on once the person said yes, and says what is
//!   left to choose. That is always the daemon's answer, never a list kept
//!   here: leaving at any point leaves nothing to undo.
//! - [`Decision`] is a person's answer about one setting, and [`decide`]
//!   carries it out.
//! - [`share`] and [`stop`] are the person's explicit choices to give this
//!   machine's settings to the others, and to end syncing here.
//!
//! Every value and name here may come from another machine; the texts are
//! safe to write to a terminal as they are.

mod decision;
mod keys;
mod labels;
mod restore;
mod steps;
mod unchecked;
mod view;

pub(crate) use decision::Decision;
pub(crate) use labels::mode_allows;
pub(crate) use restore::{stop, NoRestore, Stop};
pub(crate) use steps::{
    decide, follow_the_same, keep_all, read_until, set_up, share, Outcome, Started, SyncError,
};
pub(crate) use view::{
    is_near, restricted_here, restricted_there, Allows, Counts, Setting, Side, Standing, Syncs,
    Unreadable, View, Waiting,
};

#[cfg(test)]
#[path = "machines_sync_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "unchecked_tests.rs"]
mod unchecked_tests;
