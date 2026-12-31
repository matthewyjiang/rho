use std::io::Write;

use super::projection::{Attachment, Block, Role, Transcript};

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
