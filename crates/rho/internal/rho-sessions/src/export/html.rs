use std::io::{self, Write};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use rho_sdk::model::ToolCall;
use sha2::{Digest, Sha256};

use super::{
    escape_html as escape, format_clock, format_datetime, local_datetime, markdown,
    projection::{Attachment, Block, Entry, Output, Role, Transcript},
};

const SCRIPT: &str = include_str!("reader.js");

pub(super) fn write(transcript: &Transcript<'_>, out: &mut impl Write) -> anyhow::Result<()> {
    let title = escape(transcript.title);
    let digest = STANDARD.encode(Sha256::digest(SCRIPT.replace("\r\n", "\n")));
    writeln!(
        out,
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'sha256-{digest}'; style-src 'unsafe-inline'; img-src data:; base-uri 'none'; form-action 'none'">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title} · Rho</title>
<style>{}</style></head><body id="top">
{}
<div class="layout"><nav aria-label="Jump to turn">"#,
        include_str!("reader.css"),
        include_str!("toolbar.html")
    )?;
    for (index, entry) in transcript
        .messages
        .iter()
        .filter(|entry| entry.role == Role::User)
        .enumerate()
    {
        let number = index + 1;
        let prompt = entry
            .blocks
            .iter()
            .find_map(|block| match block {
                Block::Text(text) if !text.trim().is_empty() => Some(text.as_ref()),
                _ => None,
            })
            .unwrap_or("Attachment");
        // The rail is 15rem wide. Use a short excerpt; the full prompt stays in the turn.
        let mut words = prompt
            .split_whitespace()
            .flat_map(|word| word.chars().chain([' ']));
        let mut label = words.by_ref().take(32).collect::<String>();
        if words.next().is_some() {
            label.push('…');
        }
        writeln!(
            out,
            r##"<a href="#turn-{number}"><span>{number}</span> {}</a>"##,
            escape(label.trim())
        )?;
    }
    write!(
        out,
        "</nav><main><div class=\"title\"><h1 data-search>{title}</h1>"
    )?;
    if let Some(created) = transcript.created_at {
        let date = local_datetime(created).map_or_else(
            || created.to_string(),
            |d| d.format("%b %-d, %Y").to_string(),
        );
        write!(out, "<time data-search>{date}</time>")?;
    }
    writeln!(out, "</div>")?;
    let mut turn = 0;
    for entry in &transcript.messages {
        if entry.role == Role::User {
            if turn != 0 {
                writeln!(out, "</section>")?;
            }
            turn += 1;
            writeln!(
                out,
                r#"<section id="turn-{turn}" tabindex="-1" aria-label="Turn {turn}">"#
            )?;
        }
        message(out, entry)?;
    }
    if turn != 0 {
        writeln!(out, "</section>")?;
    }
    writeln!(
        out,
        r##"<footer><a href="#top" aria-label="Back to top">↑</a></footer></main></div>
<script>{SCRIPT}</script></body></html>"##
    )?;
    Ok(())
}

fn time(out: &mut impl Write, timestamp: Option<u64>) -> io::Result<()> {
    if let Some(timestamp) = timestamp {
        write!(
            out,
            r#"<time data-search title="{}">{}</time>"#,
            format_datetime(timestamp),
            format_clock(timestamp)
        )?;
    }
    Ok(())
}

fn message(out: &mut impl Write, entry: &Entry<'_>) -> anyhow::Result<()> {
    let mut author = true;
    let mut work = false;
    for block in &entry.blocks {
        if let Block::Tool { call, result } = block {
            if !work {
                write!(out, "<div class=\"work\">")?;
                work = true;
            }
            tool(out, *call, result.as_ref(), entry.timestamp)?;
            continue;
        }
        if work {
            writeln!(out, "</div>")?;
            work = false;
        }
        let user = entry.role == Role::User;
        if user {
            write!(out, "<div class=\"prompt\">")?;
        }
        if author {
            write!(
                out,
                "<div class=\"author\"><span class=\"sr\">{}</span>",
                match entry.role {
                    Role::User => "You",
                    Role::Assistant => "Rho",
                    Role::Notice => "Notice",
                    Role::Tool => "Tool",
                }
            )?;
            time(out, entry.timestamp)?;
            write!(out, "</div>")?;
            author = false;
        }
        match block {
            Block::Text(text) if user => write!(out, "<h2 data-search>{}</h2>", escape(text))?,
            Block::Text(text) => {
                write!(out, "<div data-search class=\"reply\">")?;
                markdown::write_html(out, text)?;
                write!(out, "</div>")?;
            }
            Block::Notice(text) => write!(
                out,
                "<pre data-search class=\"notice\">{}</pre>",
                escape(text)
            )?,
            Block::Image(attachment) => image(out, attachment)?,
            Block::Aborted => write!(out, "<p data-search>Operation aborted</p>")?,
            Block::Tool { .. } => unreachable!(),
        }
        if user {
            writeln!(out, "</div>")?;
        }
    }
    if work {
        writeln!(out, "</div>")?;
    }
    Ok(())
}

fn image(out: &mut impl Write, attachment: &Attachment<'_>) -> io::Result<()> {
    match attachment {
        Attachment::Raster(image) => writeln!(
            out,
            r#"<img alt="Attached image" src="data:{};base64,{}">"#,
            image.mime_type, image.data
        ),
        Attachment::Unsupported => writeln!(out, "<p data-search>Unsupported image</p>"),
    }
}

fn tool(
    out: &mut impl Write,
    call: Option<&ToolCall>,
    result: Option<&Output<'_>>,
    timestamp: Option<u64>,
) -> anyhow::Result<()> {
    write!(
        out,
        r#"<details class="tool"><summary><svg class="right" aria-hidden="true" viewBox="0 0 24 24"><path d="M9 6l6 6-6 6"/></svg><span data-search>"#
    )?;
    if let Some(call) = call {
        write!(out, "{}", escape(&call.name))?;
        if let Some(label) = ["path", "file_path", "command", "query", "description"]
            .iter()
            .find_map(|key| call.arguments.get(key)?.as_str())
        {
            write!(out, " {}", escape(label))?;
        }
    } else {
        write!(out, "Tool result")?;
    }
    write!(out, "</span>")?;
    let status = result.map_or("no result", |r| r.status);
    if status != "ok" {
        write!(out, "<strong data-search>{status}</strong>")?;
    }
    time(out, timestamp)?;
    write!(out, "</summary><div class=\"payload\">")?;
    if let Some(call) = call {
        if let Some(patch) = call
            .arguments
            .get("input")
            .and_then(|v| v.as_str())
            .filter(|_| {
                call.name == "apply_patch"
                    && call
                        .arguments
                        .as_object()
                        .is_some_and(|args| args.len() == 1)
            })
        {
            write!(out, "<pre data-search><code class=\"language-diff\">")?;
            for line in patch.split_inclusive('\n') {
                match line.as_bytes().first() {
                    Some(b'+') => write!(out, "<span class=\"add\">{}</span>", escape(line))?,
                    Some(b'-') => write!(out, "<span class=\"remove\">{}</span>", escape(line))?,
                    _ => write!(out, "{}", escape(line))?,
                }
            }
            write!(out, "</code></pre>")?;
        } else {
            write!(
                out,
                "<pre data-search><code class=\"language-json\">{}</code></pre>",
                escape(&serde_json::to_string_pretty(&call.arguments)?)
            )?;
        }
    }
    if let Some(result) = result {
        time(out, result.timestamp)?;
        write!(
            out,
            "<pre data-search><code>{}</code></pre>",
            escape(result.content)
        )?;
        for attachment in &result.images {
            image(out, attachment)?;
        }
    }
    writeln!(out, "</div></details>")?;
    Ok(())
}
