//! Triggers: each sends a prompt to a session on a clock or when run by
//! hand, with the new lines a check command printed, if it has one.
//!
//! - [`due`]: when a trigger is due, by the wall clock.
//! - [`seen`]: which lines of a check's output are new.
//! - [`limits`]: how many triggers there may be, and how often one runs.
//! - [`run`]: one run, until a turn read it.
//! - [`reading`]: the runs turns read, until their sessions are saved.
//! - [`record`]: one trigger as it was set, and where it stands.
//! - [`told`]: which of its problems the user's hooks heard of.
//! - [`rights`]: what an agent may do with one that sends beyond its session.
//! - [`book`]: every trigger, kept in one file by [`store`].
//! - [`check`]: running a check.
//! - [`delivery`]: a run as the turn that takes it reads it.
//! - [`wording`]: a trigger in words.
//! - [`service`]: the one way to all of it. The daemon's sessions drive its
//!   clock and open the sessions runs go to
//!   (`daemon_host::sessions::triggers`).
//!
//! An agent whose turn took a run can't add or change a trigger until a
//! person writes in its session, so what a check brings from outside can't
//! multiply. Neither can a session it prompts, steers or answers meanwhile,
//! nor its `rho triggers add`, which names its session ([`By::Agent`]). It is
//! no sandbox: a command runs as the user.

mod book;
mod check;
mod delivery;
mod due;
mod limits;
mod reading;
mod record;
mod rights;
mod run;
mod seen;
mod service;
mod store;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod told;
mod wording;

pub use book::{Destination, NewSession, Undelivered, START_GAP};
pub use delivery::{RunBatch, TriggerInbox};
pub use record::{By, HeldTrigger, Refused, Saved};
pub use rights::{Act, Rights};
pub use run::{Opened, Opening, RunTurn};
pub use service::{TriggerHost, Triggers, CLOCK_LOOK};
pub use wording::{
    added, added_line, as_trigger, facts, in_full, ran, time_of, when, why_failed, Standing,
};

// Its words are what a model searches the tools for; `search_tests.rs` holds
// them to it.
pub const DESCRIPTION: &str = "\
Run a prompt in this session on a schedule, such as every hour or every day at 09:00, or when \
something happens, such as when CI fails: a recurring task, cron job, timer, reminder or poll, \
or a watch that polls anything a command can check.

`add` creates or replaces the trigger `name`, `run` runs it now, `pause`, `resume`, `remove`, \
and `list` shows them all.

With a `check`, only lines it did not print before are sent, with the prompt, and nothing when \
there are none. So have it print one line for each thing worth waking for, with an id in it, and \
exit 0. Repeating checks count setup output as seen. With `once`, the first result wins.

Remove a trigger you added as soon as its job is done or what it runs in is gone, without being \
asked.";
