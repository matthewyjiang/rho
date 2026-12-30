//! Standalone Markdown and the existing CLI/TUI JSON contract.

use super::projection::{Attachment, Block, Role, Transcript};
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

pub(super) fn write_markdown(
    transcript: &Transcript<'_>,
    out: &mut impl Write,
) -> anyhow::Result<()> {
    writeln!(out, "# {}\n", heading(transcript.title))?;
    if let Some(created) = transcript.created_at {
        writeln!(out, "{}\n", super::format_datetime(created))?;
    }
    for entry in &transcript.messages {
        match entry.role {
            Role::User => writeln!(out, "## You\n")?,
            Role::Assistant => writeln!(out, "## Rho\n")?,
            Role::Tool => (),
            Role::Notice => writeln!(out, "## Notice\n")?,
        }
        if let Some(time) = entry.timestamp {
            writeln!(out, "{}\n", super::format_datetime(time))?;
        }
        for block in &entry.blocks {
            match block {
                // Keep source with active markup or unbalanced fences literal.
                Block::Text(text) if text.contains(['<', '[', '`', '~']) => fenced(out, "", text)?,
                // Markdown drops an indent, which says that a line goes on
                // what someone on Discord says.
                Block::Text(text) if entry.role == Role::User && text.contains("\n  ") => {
                    fenced(out, "", text)?;
                }
                Block::Text(text) => writeln!(out, "{text}\n")?,
                Block::Notice(text) => fenced(out, "", text)?,
                Block::Image(attachment) => image(out, attachment)?,
                Block::Aborted => writeln!(out, "_Operation aborted_\n")?,
                Block::Tool { call, result } => {
                    let name = call.map_or("tool result", |call| call.name.as_str());
                    let status = result.as_ref().map_or("no result", |result| result.status);
                    writeln!(out, "### `{}` ({status})\n", heading(name))?;
                    if let Some(call) = call {
                        fenced(out, "json", &serde_json::to_string_pretty(&call.arguments)?)?;
                    }
                    if let Some(result) = result {
                        if let Some(time) = result.timestamp {
                            writeln!(out, "{}\n", super::format_datetime(time))?;
                        }
                        fenced(out, "", result.content)?;
                        for attachment in &result.images {
                            image(out, attachment)?;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn heading(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('[', "&#91;")
        .replace('`', "&#96;")
}

fn image(out: &mut impl Write, attachment: &Attachment<'_>) -> std::io::Result<()> {
    match attachment {
        Attachment::Raster(image) => writeln!(
            out,
            "![attached image](data:{};base64,{})\n",
            image.mime_type, image.data
        ),
        Attachment::Unsupported => writeln!(out, "_Unsupported image_\n"),
    }
}

fn fenced(out: &mut impl Write, language: &str, body: &str) -> std::io::Result<()> {
    let longest = body.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let ticks = "`".repeat((longest + 1).max(3));
    writeln!(out, "{ticks}{language}")?;
    write!(out, "{body}")?;
    if !body.ends_with('\n') {
        writeln!(out)?;
    }
    writeln!(out, "{ticks}\n")
}
