mod session_cost;
use rho_sessions::usage::Ledger;
pub(crate) use session_cost::session_usage;

/// The usage ledger to record to: none in a unit test, which must leave the
/// person's own alone. A caller passes its own `cfg!(test)`, as that is false
/// here in the build another crate's unit tests link.
pub(crate) fn ledger(unit_test: bool) -> Ledger {
    if unit_test {
        Ledger::Disabled
    } else {
        Ledger::Default
    }
}
