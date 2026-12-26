use std::{io::Cursor, path::Path, sync::Arc};

use image::ImageFormat;
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncReadExt;

use crate::{
    document::{
        extract_document_from_bytes_async, render_extracted_document, MAX_DOCUMENT_INPUT_BYTES,
    },
    host_files::{HostTextFiles, TextRoute},
    image_format::{supported_image_mime_type, MAX_IMAGE_FILE_BYTES},
    seen_files::{FileVersion, SeenFiles},
    text_view::{read_text_window, select_window, TextWindow, CHUNK_SIZE},
    tool::*,
};

pub struct ReadFile;
#[derive(Deserialize)]
struct Args {
    path: String,
    offset: Option<usize>,
    limit: Option<usize>,
}

impl Tool for ReadFile {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "read_file".into(),
            description: "Reads a UTF-8 text/source file, extracts text from PDF, DOCX, XLSX, XLS, or ODS documents, or reads a PNG, JPEG, GIF, or WebP image. Text and source files return a path header plus numbered N:line rows. offset/limit select which rows are shown. Files larger than 256 KiB keep only the selected window in memory. offset and limit apply to UTF-8 text files only.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "offset": {"type": "integer", "minimum": 1},
                    "limit": {"type": "integer", "minimum": 1}
                },
                "required": ["path"]
            }),
        }
    }

    fn call<'a>(
        &'a self,
        args: serde_json::Value,
        ctx: ToolContext,
        id: String,
    ) -> AppToolFuture<'a> {
        Box::pin(async move {
            let args: Args = serde_json::from_value(args)?;
            let path = resolve_path(&ctx.cwd, &args.path);
            let display_path = compact_display_path(&ctx.cwd, &args.path);
            let output = read_file_content(
                &path,
                &display_path,
                args.offset,
                args.limit,
                ctx.max_output_bytes,
                /*host_files*/ None,
                &SeenFiles::default(),
            )
            .await?;
            Ok(ToolResult::succeeded(id, output.content))
        })
    }
}

pub(super) fn read_file_display_content(
    cwd: &std::path::Path,
    path: &str,
    args: &serde_json::Value,
) -> String {
    let path = compact_display_path(cwd, path);
    let offset = args
        .get("offset")
        .and_then(|offset| offset.as_u64())
        .and_then(|offset| usize::try_from(offset).ok());
    let limit = args
        .get("limit")
        .and_then(|limit| limit.as_u64())
        .and_then(|limit| usize::try_from(limit).ok());

    if offset.is_none() && limit.is_none() {
        return path;
    }

    let start = offset.unwrap_or(1);
    let end = limit
        .map(|limit| start.saturating_add(limit).saturating_sub(1).to_string())
        .unwrap_or_else(|| "end".into());
    format!("{path}:{start}-{end}")
}

pub(super) struct ImageAsset {
    pub(super) media_type: &'static str,
    pub(super) bytes: Vec<u8>,
}

/// A read bounded by the output byte budget: `content` is final model text.
pub(super) struct ReadFileContent {
    pub(super) content: String,
    /// The lines `content` shows whole, for UTF-8 text views; `None` for
    /// images and extracted documents.
    pub(super) window: Option<TextWindow<'static>>,
    pub(super) image: Option<ImageAsset>,
    pub(super) preview_error: Option<String>,
}

impl ReadFileContent {
    fn text(display_path: &str, window: TextWindow<'_>, max_output_bytes: usize) -> Self {
        let (content, window) = window.render_bounded(display_path, max_output_bytes);
        Self {
            content,
            window,
            image: None,
            preview_error: None,
        }
    }

    fn without_window(
        content: String,
        max_output_bytes: usize,
        preview_error: Option<String>,
    ) -> Self {
        Self {
            content: truncate(content, max_output_bytes),
            window: None,
            image: None,
            preview_error,
        }
    }

    fn image(content: String, max_output_bytes: usize, image: ImageAsset) -> Self {
        Self {
            image: Some(image),
            ..Self::without_window(content, max_output_bytes, /*preview_error*/ None)
        }
    }
}

/// Reads a file for the model. Kind and size come from local disk. A UTF-8
/// text file the host serves shows the host's text, which includes unsaved
/// edits; the host returns it whole, so its view is windowed in memory.
///
/// `seen` records the file, whole even when only a part is shown. It also
/// records one the read can't show because of its kind or size: the agent now
/// knows that, and could learn no more from another read.
pub(super) async fn read_file_content(
    path: &Path,
    display_path: &str,
    offset: Option<usize>,
    limit: Option<usize>,
    max_output_bytes: usize,
    host_files: Option<&Arc<dyn HostTextFiles>>,
    seen: &SeenFiles,
) -> Result<ReadFileContent, ToolError> {
    let route = TextRoute::for_path(host_files, path);
    let mut file = tokio::fs::File::open(path).await?;
    let source_len = file.metadata().await?.len();

    // Range reads are always numbered text views of the UTF-8 body. The
    // footer reports the whole-file line count, so the document size limit
    // still applies. Files larger than one chunk are scanned once; only the
    // selected window is kept.
    // A host-served range read checks the file on disk like a whole read,
    // below, and then windows the host's text.
    let ranged = offset.is_some() || limit.is_some();
    if ranged && !route.is_host() {
        check_document_size(path, display_path, source_len, &route, seen).await?;
        if source_len > CHUNK_SIZE as u64 {
            let window = read_text_window(path, source_len, offset, limit, seen).await?;
            return Ok(ReadFileContent::text(
                display_path,
                window,
                max_output_bytes,
            ));
        }
        let mut bytes =
            Vec::with_capacity(source_len.min(MAX_DOCUMENT_INPUT_BYTES as u64 + 1) as usize);
        (&mut file)
            .take(MAX_DOCUMENT_INPUT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() > MAX_DOCUMENT_INPUT_BYTES {
            return Err(ToolError::Message(format!(
                "document '{}' is larger than the {MAX_DOCUMENT_INPUT_BYTES} byte input limit",
                path.display()
            )));
        }
        let text = String::from_utf8(bytes).map_err(|error| {
            seen.saw(path, FileVersion::of(error.as_bytes()));
            ToolError::Message(format!(
                "could not read '{}' as UTF-8 text: {error}",
                path.display()
            ))
        })?;
        let window = select_window(&text, offset, limit).map_err(ToolError::Message)?;
        seen.saw(path, FileVersion::of(text.as_bytes()));
        return Ok(ReadFileContent::text(
            display_path,
            window,
            max_output_bytes,
        ));
    }

    let mut header = [0_u8; 12];
    let header_len = file.read(&mut header).await?;
    if let Some(mime_type) = supported_image_mime_type(&header[..header_len]).filter(|_| !ranged) {
        return read_image_content(
            path,
            file,
            display_path,
            mime_type,
            &header[..header_len],
            max_output_bytes,
            seen,
        )
        .await;
    }

    check_document_size(path, display_path, source_len, &route, seen).await?;
    let mut bytes = Vec::with_capacity(source_len as usize);
    bytes.extend_from_slice(&header[..header_len]);
    (&mut file)
        .take(MAX_DOCUMENT_INPUT_BYTES as u64 + 1 - header_len as u64)
        .read_to_end(&mut bytes)
        .await?;
    // Plain UTF-8 sources show the text edits read from the same route (disk
    // or host). Rich documents keep the extractor path.
    if ranged || !is_rich_document_path(path, &bytes) {
        let disk_text = String::from_utf8(bytes).map_err(|error| {
            seen.saw(path, FileVersion::of(error.as_bytes()));
            ToolError::Message(format!(
                "file '{}' is not valid UTF-8 text: {error}",
                path.display()
            ))
        })?;
        let text = match route {
            TextRoute::Disk => disk_text,
            TextRoute::Host(_) => route.read(path, display_path).await?,
        };
        let window = select_window(&text, offset, limit).map_err(ToolError::Message)?;
        seen.saw(path, FileVersion::of(text.as_bytes()));
        return Ok(ReadFileContent::text(
            display_path,
            window,
            max_output_bytes,
        ));
    }

    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    seen.saw(path, FileVersion::of(&bytes));
    let document = extract_document_from_bytes_async(name, bytes)
        .await
        .map_err(|error| ToolError::Message(error.to_string()))?;
    Ok(ReadFileContent::without_window(
        render_extracted_document(&document),
        max_output_bytes,
        /*preview_error*/ None,
    ))
}

/// Records a file too large to show. Nothing else reads it whole, so it is
/// read only if there is a record to bring up to date: without one, `write`
/// checks nothing. The host's text counts if it holds the file, as `write`
/// compares it; no buffer is expected to hold a file that is not UTF-8.
async fn saw_too_large(
    path: &Path,
    display_path: &str,
    route: &TextRoute,
    seen: &SeenFiles,
) -> Result<(), ToolError> {
    if seen.version(path).is_none() {
        return Ok(());
    }
    if let Some(text) = route.read_if_held(path, display_path).await? {
        seen.saw(path, FileVersion::of(text.as_bytes()));
        return Ok(());
    }
    let mut file = tokio::fs::File::open(path).await?;
    let mut version = FileVersion::EMPTY;
    let mut chunk = vec![0_u8; CHUNK_SIZE];
    loop {
        match file.read(&mut chunk).await? {
            0 => break,
            read => version.push(&chunk[..read]),
        }
    }
    seen.saw(path, version);
    Ok(())
}

async fn check_document_size(
    path: &Path,
    display_path: &str,
    source_len: u64,
    route: &TextRoute,
    seen: &SeenFiles,
) -> Result<(), ToolError> {
    if source_len > MAX_DOCUMENT_INPUT_BYTES as u64 {
        saw_too_large(path, display_path, route, seen).await?;
        return Err(ToolError::Message(format!(
            "document '{}' is {source_len} bytes; the input limit is {MAX_DOCUMENT_INPUT_BYTES} bytes",
            path.display()
        )));
    }
    Ok(())
}

async fn read_image_content(
    path: &Path,
    mut file: tokio::fs::File,
    display_path: &str,
    mime_type: &'static str,
    header: &[u8],
    max_output_bytes: usize,
    seen: &SeenFiles,
) -> Result<ReadFileContent, ToolError> {
    let source_len = file.metadata().await?.len();
    let content = format!("{mime_type} image ({source_len} bytes)");
    if source_len > MAX_IMAGE_FILE_BYTES {
        saw_too_large(path, display_path, &TextRoute::Disk, seen).await?;
        return Ok(ReadFileContent::without_window(
            content,
            max_output_bytes,
            Some(format!(
                "image preview unavailable: file exceeds the {MAX_IMAGE_FILE_BYTES} byte preview limit"
            )),
        ));
    }

    let mut bytes = Vec::with_capacity(source_len as usize);
    bytes.extend_from_slice(header);
    (&mut file)
        .take(MAX_IMAGE_FILE_BYTES + 1 - header.len() as u64)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() as u64 > MAX_IMAGE_FILE_BYTES {
        saw_too_large(path, display_path, &TextRoute::Disk, seen).await?;
        return Ok(ReadFileContent::without_window(
            content,
            max_output_bytes,
            Some(format!(
                "image preview unavailable: file exceeds the {MAX_IMAGE_FILE_BYTES} byte preview limit"
            )),
        ));
    }
    seen.saw(path, FileVersion::of(&bytes));
    let content = format!("{mime_type} image ({} bytes)", bytes.len());
    let display_path = display_path.to_string();
    match tokio::task::spawn_blocking(move || thumbnail_png(bytes)).await {
        Ok(Ok(thumbnail)) => Ok(ReadFileContent::image(
            content,
            max_output_bytes,
            ImageAsset {
                media_type: "image/png",
                bytes: thumbnail,
            },
        )),
        Ok(Err((error, bytes))) => match String::from_utf8(bytes) {
            Ok(text) => {
                let window = select_window(&text, None, None).map_err(ToolError::Message)?;
                Ok(ReadFileContent::text(
                    &display_path,
                    window,
                    max_output_bytes,
                ))
            }
            Err(_) => Ok(ReadFileContent::without_window(
                content,
                max_output_bytes,
                Some(format!("image preview unavailable: {error}")),
            )),
        },
        Err(error) => Ok(ReadFileContent::without_window(
            content,
            max_output_bytes,
            Some(format!("image preview task failed: {error}")),
        )),
    }
}

fn thumbnail_png(bytes: Vec<u8>) -> Result<Vec<u8>, (image::ImageError, Vec<u8>)> {
    let result = (|| {
        let thumbnail = crate::decode_preview_image(&bytes)?;
        let mut encoded = Cursor::new(Vec::new());
        thumbnail.write_to(&mut encoded, ImageFormat::Png)?;
        Ok(encoded.into_inner())
    })();
    result.map_err(|error| (error, bytes))
}

fn is_rich_document_path(path: &Path, bytes: &[u8]) -> bool {
    if bytes.starts_with(b"%PDF-") {
        return true;
    }
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    matches!(
        extension.as_deref(),
        Some("pdf" | "docx" | "xlsx" | "xls" | "ods")
    )
}

#[cfg(test)]
#[path = "read_file_tests.rs"]
mod tests;
