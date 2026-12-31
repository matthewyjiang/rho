//! Render the active session path to a caller-owned sink.

use std::io::Write;

use crate::session::SessionExport;

mod html;
mod markdown;
mod projection;
mod transcript;

/// JSON here contains only the filtered display projection, not the saved messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderFormat {
    Html,
    Markdown,
    Json,
}

#[derive(Clone, Copy)]
pub struct TranscriptOptions {
    pub format: RenderFormat,
    pub images: bool,
    pub tools: bool,
    pub timestamps: bool,
}

/// Render an active display snapshot. The sink owns the byte limit and
/// cancellation; on any error discard the entire output, including its prefix.
pub fn render_transcript(
    export: &SessionExport,
    options: TranscriptOptions,
    writer: &mut impl Write,
) -> anyhow::Result<()> {
    let transcript = projection::Transcript::new(export, options);
    match options.format {
        RenderFormat::Html => html::write(&transcript, writer)?,
        RenderFormat::Markdown => transcript::write_markdown(&transcript, writer)?,
        RenderFormat::Json => serde_json::to_writer_pretty(writer, &transcript)?,
    }
    Ok(())
}

fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn format_datetime(unix_secs: u64) -> String {
    local_datetime(unix_secs).map_or_else(
        || unix_secs.to_string(),
        |time| time.format("%Y-%m-%d %H:%M:%S").to_string(),
    )
}

fn format_clock(unix_secs: u64) -> String {
    local_datetime(unix_secs).map_or_else(
        || unix_secs.to_string(),
        |time| time.format("%H:%M:%S").to_string(),
    )
}

fn local_datetime(unix_secs: u64) -> Option<chrono::DateTime<chrono::Local>> {
    let timestamp = i64::try_from(unix_secs).ok()?;
    Some(chrono::DateTime::from_timestamp(timestamp, 0)?.with_timezone(&chrono::Local))
}
