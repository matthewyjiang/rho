//! Durable, provider-neutral accounting for individual model requests.

mod compaction;
mod event;
mod migrations;
mod model_request;
pub mod pricing;
mod recorder;
pub mod report;
mod sdk;

pub mod session_tokens;
mod sqlite;

pub(crate) use compaction::{save_compaction, save_compaction_and_wait};
pub use model_request::{
    content_filtered, is_content_filtered, send_recorded, send_recorded_observing,
    send_recorded_with, RecordedRequest, CONTENT_FILTERED,
};
#[derive(Clone, Copy, Debug)]
pub enum Ledger {
    Default,
    Disabled,
}
impl Ledger {
    pub async fn recording(self) -> rho_sdk::ProviderRequestUsageRecording {
        match self {
            Self::Default => sdk::default_recording().await,
            Self::Disabled => Default::default(),
        }
    }
}

pub use event::{RequestOutcome, UsageEvent};
pub use recorder::{RecordOutcome, UsageRecorder};
pub use sqlite::SqliteUsageRecorder;

/// Failure to initialize or write the usage ledger.
#[derive(Debug, thiserror::Error)]
pub enum UsageLedgerError {
    #[error("usage ledger I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("usage ledger SQLite operation failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// The transaction this write shared with others failed as a whole.
    #[error("usage ledger write failed: {0:#}")]
    SharedWrite(anyhow::Error),
    #[error("usage field {field} value {value} exceeds SQLite's signed integer range")]
    IntegerOverflow { field: &'static str, value: u64 },
    #[error("usage ledger schema version {found} is newer than supported version {supported}")]
    UnsupportedSchema { found: i64, supported: i64 },
    #[error("could not determine the Rho data directory")]
    DataDirectory,
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
