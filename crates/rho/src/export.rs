//! Render saved sessions as shareable transcripts.
//!
//! HTML keeps self-contained styling. Markdown and JSON cover notes and
//! scripts. Format follows an explicit choice or the output path extension.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use clap::ValueEnum;

use crate::session::{Session, SessionExport};

mod html;
mod projection;
#[cfg(test)]
#[path = "export_tests.rs"]
mod tests;

#[path = "export/markdown.rs"]
mod markdown;
#[path = "export/transcript.rs"]
mod transcript;

const TITLE_SLUG_MAX_CHARS: usize = 40;

/// Supported session export formats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
pub enum ExportFormat {
    /// Self-contained HTML transcript with rendered Markdown.
    #[default]
    Html,
    /// Plain Markdown transcript.
    Markdown,
    /// Structured JSON document of the active transcript path.
    Json,
}

impl ExportFormat {
    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Markdown => "md",
            Self::Json => "json",
        }
    }

    pub(crate) fn from_extension(extension: &str) -> Option<Self> {
        match extension.to_ascii_lowercase().as_str() {
            "html" | "htm" => Some(Self::Html),
            "md" | "markdown" => Some(Self::Markdown),
            "json" => Some(Self::Json),
            _ => None,
        }
    }
}

/// Options for writing a session transcript to disk.
#[derive(Clone, Debug, Default)]
pub struct ExportWriteOptions<'a> {
    /// Raw path from `/export` or `--output`. Empty selects the default file.
    pub path_arg: &'a str,
    /// Explicit format. When absent, the path extension selects the format.
    pub format: Option<ExportFormat>,
    /// Overwrite an existing file. Without this, an existing target is refused.
    pub force: bool,
}

/// Load the session matching `id_prefix`, render it, and write the file.
///
/// Empty `path_arg` writes under `~/.rho/exports/` (or `$RHO_HOME/exports/`)
/// with a timestamped default name. A directory argument receives that default
/// name. Relative paths resolve against `cwd`.
pub fn write_session_export(
    cwd: &Path,
    id_prefix: &str,
    options: &ExportWriteOptions<'_>,
) -> anyhow::Result<PathBuf> {
    let export = Session::export_by_id(cwd, id_prefix)?;
    write_export(cwd, options, &export)
}

pub(crate) fn write_export(
    cwd: &Path,
    options: &ExportWriteOptions<'_>,
    export: &SessionExport,
) -> anyhow::Result<PathBuf> {
    let (path, format) = resolve_output_target(cwd, options, export)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(cwd))?;
    {
        let mut writer = io::BufWriter::new(file.as_file_mut());
        match format {
            ExportFormat::Json => transcript::write_legacy_json(export, &mut writer)?,
            ExportFormat::Html | ExportFormat::Markdown => render_transcript(
                export,
                TranscriptOptions {
                    format,
                    images: true,
                    tools: true,
                    timestamps: true,
                },
                &mut writer,
            )?,
        }
        writer.flush()?;
    }
    file.as_file().sync_all()?;
    if options.force {
        file.persist(&path)?;
    } else if let Err(error) = file.persist_noclobber(&path) {
        if error.error.kind() == io::ErrorKind::AlreadyExists {
            anyhow::bail!(
                "refusing to overwrite {}; pass --force to replace it",
                path.display()
            );
        }
        return Err(error.error.into());
    }
    Ok(path)
}

/// Test helper that forces HTML and overwrites, matching the old write path.
#[cfg(all(test, unix))]
pub(crate) fn write_export_html(
    cwd: &Path,
    path_arg: &str,
    export: &SessionExport,
) -> anyhow::Result<PathBuf> {
    write_export(
        cwd,
        &ExportWriteOptions {
            path_arg,
            format: Some(ExportFormat::Html),
            force: true,
        },
        export,
    )
}

pub(crate) fn resolve_output_target(
    cwd: &Path,
    options: &ExportWriteOptions<'_>,
    export: &SessionExport,
) -> anyhow::Result<(PathBuf, ExportFormat)> {
    resolve_output_target_with(cwd, options, export, default_export_dir)
}

fn resolve_output_target_with(
    cwd: &Path,
    options: &ExportWriteOptions<'_>,
    export: &SessionExport,
    default_export_dir: impl FnOnce() -> anyhow::Result<PathBuf>,
) -> anyhow::Result<(PathBuf, ExportFormat)> {
    let path_arg = options.path_arg.trim();
    let default_format = options.format.unwrap_or(ExportFormat::Html);
    let default_name = default_file_name(export, default_format);

    if path_arg.is_empty() {
        return Ok((default_export_dir()?.join(default_name), default_format));
    }

    let path = PathBuf::from(path_arg);
    let path = if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    };

    if path.is_dir() {
        return Ok((
            path.join(default_file_name(export, default_format)),
            default_format,
        ));
    }

    let path_extension = path_extension_str(&path);
    let extension_format = path_extension.and_then(ExportFormat::from_extension);

    let format = match (options.format, extension_format) {
        (Some(explicit), Some(from_ext)) if explicit != from_ext => {
            anyhow::bail!(
                "export format {:?} does not match path extension '.{}'; use .{} or omit --format",
                explicit,
                path_extension.unwrap_or(""),
                explicit.extension()
            );
        }
        (Some(explicit), None) if path_extension.is_some() => {
            anyhow::bail!(
                "export format {:?} does not match path extension '.{}'; use .{} or omit --format",
                explicit,
                path_extension.unwrap_or(""),
                explicit.extension()
            );
        }
        (Some(explicit), None) => {
            // No extension with an explicit format: append the format extension.
            let path = path.with_extension(explicit.extension());
            return Ok((path, explicit));
        }
        (Some(explicit), Some(_)) => explicit,
        (None, Some(from_ext)) => from_ext,
        (None, None) if path_extension.is_some() => {
            anyhow::bail!(
                "unknown export extension '.{}'; use .html, .md, or .json",
                path_extension.unwrap_or("")
            );
        }
        (None, None) => {
            // No extension: treat the path as a stem and append the default format.
            let path = path.with_extension(default_format.extension());
            return Ok((path, default_format));
        }
    };

    Ok((path, format))
}

fn path_extension_str(path: &Path) -> Option<&str> {
    path.extension().and_then(|extension| extension.to_str())
}

fn default_export_dir() -> anyhow::Result<PathBuf> {
    Ok(crate::paths::rho_dir()?.join("exports"))
}

fn default_file_name(export: &SessionExport, format: ExportFormat) -> String {
    let short_id = crate::presentation::label::short_id(&export.id);
    let stamp = format_file_stamp(export.updated_at);
    let slug = export
        .title
        .as_deref()
        .and_then(title_slug)
        .map(|slug| format!("-{slug}"))
        .unwrap_or_default();
    format!(
        "rho-session-{short_id}-{stamp}{slug}.{}",
        format.extension()
    )
}

pub(crate) fn format_file_stamp(unix_secs: u64) -> String {
    local_datetime(unix_secs).map_or_else(
        || unix_secs.to_string(),
        |time| time.format("%Y%m%d-%H%M%S").to_string(),
    )
}

fn title_slug(title: &str) -> Option<String> {
    let mut slug = String::new();
    let mut previous_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            previous_dash = false;
        } else if !slug.is_empty() && !previous_dash {
            slug.push('-');
            previous_dash = true;
        }
        if slug.chars().count() >= TITLE_SLUG_MAX_CHARS {
            break;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        None
    } else {
        Some(slug)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct TranscriptOptions {
    pub format: ExportFormat,
    pub images: bool,
    pub tools: bool,
    pub timestamps: bool,
}

/// Render an active display snapshot. The sink owns the byte limit and
/// cancellation; on any error discard the entire output, including its prefix.
pub(crate) fn render_transcript(
    export: &SessionExport,
    options: TranscriptOptions,
    writer: &mut impl Write,
) -> anyhow::Result<()> {
    let transcript = projection::Transcript::new(export, options);
    match options.format {
        ExportFormat::Html => html::write(&transcript, writer)?,
        ExportFormat::Markdown => transcript::write_markdown(&transcript, writer)?,
        ExportFormat::Json => serde_json::to_writer_pretty(writer, &transcript)?,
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

pub(super) fn format_datetime(unix_secs: u64) -> String {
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

pub(crate) fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}
