//! Panics the TUI recovers from, which must leave the screen alone.
//!
//! The terminal's panic hook runs before `catch_unwind` returns, so it cannot
//! see that a panic will be caught. [`catch`] marks its thread while it runs
//! the work, and a hook made by [`terminal_hook`] only logs a panic on a marked
//! thread: the app keeps running on the screen it has.

use std::{
    cell::Cell,
    panic::{AssertUnwindSafe, PanicHookInfo},
};

type PanicHook = Box<dyn Fn(&PanicHookInfo<'_>) + Send + Sync>;

thread_local! {
    static HANDLED: Cell<bool> = const { Cell::new(false) };
}

/// Runs `work` and returns `None` if it panicked.
///
/// `work` must not leave state it shares with the caller half-changed; pass it
/// inputs to read and use only what it returns. A panic on a thread `work`
/// starts is not covered.
pub(super) fn catch<T>(work: impl FnOnce() -> T) -> Option<T> {
    let outer = HANDLED.replace(true);
    let result = std::panic::catch_unwind(AssertUnwindSafe(work));
    HANDLED.set(outer);
    result.ok()
}

/// The panic hook of a terminal the TUI draws on: gives the terminal back with
/// `restore`, then reports through `previous`, unless [`catch`] handles the
/// panic.
pub(super) fn terminal_hook(
    restore: impl Fn() + Send + Sync + 'static,
    previous: PanicHook,
) -> PanicHook {
    Box::new(move |info| {
        // One mark covers one panic: a second one, from a destructor while the
        // first unwinds, ends the process and must be reported.
        if HANDLED.take() {
            tracing::warn!(target: "rho_coding_agent::tui::handled_panic", %info, "recovered from a panic");
            return;
        }
        restore();
        previous(info);
    })
}

#[cfg(test)]
#[path = "handled_panic_tests.rs"]
mod tests;
