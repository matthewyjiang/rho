mod session_cost;
use rho_sessions::usage::Ledger;
pub(crate) use session_cost::session_usage;

pub(crate) fn ledger() -> Ledger {
    if cfg!(test) {
        Ledger::Disabled
    } else {
        Ledger::Default
    }
}

pub(crate) async fn default_recording() -> rho_sdk::ProviderRequestUsageRecording {
    ledger().recording().await
}
