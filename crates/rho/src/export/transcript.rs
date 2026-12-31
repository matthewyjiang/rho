//! The existing CLI/TUI JSON contract.

use rho_providers::model::Message;
use rho_sessions::session::SessionExport;
use serde::Serialize;
use std::io::Write;

#[derive(Serialize)]
struct JsonTranscript<'a> {
    id: &'a str,
    title: Option<&'a str>,
    cwd: String,
    created_at: u64,
    updated_at: u64,
    exported_at: u64,
    rho_version: &'static str,
    messages: Vec<JsonMessage<'a>>,
}

#[derive(Serialize)]
struct JsonMessage<'a> {
    timestamp: Option<u64>,
    message: &'a Message,
}

pub(super) fn write_legacy_json(
    export: &SessionExport,
    writer: &mut impl Write,
) -> serde_json::Result<()> {
    let cwd = export.cwd.file_name().map_or_else(
        || rho_other_agents::paths::display(&export.cwd),
        |name| name.to_string_lossy().into_owned(),
    );
    let document = JsonTranscript {
        id: &export.id,
        title: export.title.as_deref(),
        cwd,
        created_at: export.created_at,
        updated_at: export.updated_at,
        exported_at: rho_other_agents::subagent::unix_now_secs(),
        rho_version: env!("CARGO_PKG_VERSION"),
        messages: export
            .messages
            .iter()
            .map(|entry| JsonMessage {
                timestamp: entry.timestamp,
                message: &entry.message,
            })
            .collect(),
    };
    serde_json::to_writer_pretty(writer, &document)
}
