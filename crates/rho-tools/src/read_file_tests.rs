use std::fs;
#[cfg(feature = "document-docx")]
use std::io::{Cursor, Write};

use pretty_assertions::assert_eq;
use serde_json::json;

use crate::document::{render_extracted_document, ExtractedDocument, MAX_EXTRACTED_CHARACTERS};
use crate::text_view::format_numbered_view;
use tempfile::TempDir;

use super::*;

/// Output budget for reads whose truncation is not under test.
const UNBOUNDED: usize = usize::MAX;

fn test_context() -> (TempDir, ToolContext) {
    let dir = tempfile::tempdir().unwrap();
    let ctx = ToolContext {
        cwd: dir.path().to_path_buf(),
        max_output_bytes: 12000,
    };
    (dir, ctx)
}

#[tokio::test]
async fn reads_supported_images_without_retaining_the_source_decode() {
    let (_dir, ctx) = test_context();
    let path = ctx.cwd.join("photo.png");
    image::RgbaImage::from_pixel(2, 1, image::Rgba([1, 2, 3, 255]))
        .save(&path)
        .unwrap();
    let source_len = fs::metadata(path).unwrap().len();

    let result = ReadFile
        .call(json!({"path": "photo.png"}), ctx, "call_image".into())
        .await
        .unwrap();

    assert_eq!(
        result.content,
        format!("image/png image ({source_len} bytes)")
    );
}

// Covers: ASCII image signatures that are plain text must fall back to numbered text
// Owner: read_file tool
#[tokio::test]
async fn falls_back_to_numbered_text_when_an_ascii_signature_is_not_a_decodable_image() {
    let (_dir, ctx) = test_context();
    let path = ctx.cwd.join("fixture.txt");
    let text = "GIF89a ordinary fixture text";
    fs::write(&path, text).unwrap();

    let output = read_file_content(
        &path,
        "fixture.txt",
        None,
        None,
        UNBOUNDED,
        /*host_files*/ None,
        &SeenFiles::default(),
    )
    .await
    .unwrap();

    assert_eq!(
        output.content,
        format_numbered_view("fixture.txt", text, None, None).unwrap()
    );
    assert!(output.image.is_none());
    assert!(output.preview_error.is_none());
}

#[tokio::test]
async fn keeps_binary_image_reads_successful_when_preview_decoding_fails() {
    let (_dir, ctx) = test_context();
    let path = ctx.cwd.join("broken.png");
    fs::write(&path, b"\x89PNG\r\n\x1a\n\xffbroken").unwrap();

    let output = read_file_content(
        &path,
        "broken.png",
        None,
        None,
        UNBOUNDED,
        /*host_files*/ None,
        &SeenFiles::default(),
    )
    .await
    .unwrap();

    assert_eq!(output.content, "image/png image (15 bytes)");
    assert!(output.image.is_none());
    assert!(output
        .preview_error
        .as_deref()
        .is_some_and(|error| error.starts_with("image preview unavailable:")));
}

#[cfg(feature = "document-docx")]
// Covers: whole-file read_file calls must route supported binary documents through extraction.
// Owner: read_file tool
#[tokio::test]
async fn extracts_supported_binary_documents_for_whole_file_reads() {
    let (_dir, ctx) = test_context();
    let path = ctx.cwd.join("sample.docx");
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
    writer
        .write_all(
            br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Tool document</w:t></w:r></w:p></w:body></w:document>"#,
        )
        .unwrap();
    fs::write(&path, writer.finish().unwrap().into_inner()).unwrap();

    let result = ReadFile
        .call(json!({"path": "sample.docx"}), ctx, "call_docx".into())
        .await
        .unwrap();

    assert_eq!(result.content, "Tool document");
}

// Covers: files larger than one chunk must still return the split numbered window
// Owner: read_file tool
#[tokio::test]
async fn large_ranged_reads_match_numbered_window() {
    let (_dir, ctx) = test_context();
    let path = ctx.cwd.join("big.log");
    let mut text = String::new();
    let filler = "x".repeat(40);
    let mut lines = 0usize;
    while text.len() <= crate::text_view::CHUNK_SIZE {
        lines += 1;
        text.push_str(&format!("line-{lines:06} {filler}\n"));
    }
    for _ in 0..8 {
        lines += 1;
        text.push_str(&format!("line-{lines:06} {filler}\n"));
    }
    fs::write(&path, &text).unwrap();
    assert!(fs::metadata(&path).unwrap().len() as usize > crate::text_view::CHUNK_SIZE);

    let result = ReadFile
        .call(
            json!({"path": "big.log", "offset": lines - 2, "limit": 3}),
            ctx,
            "call_large".into(),
        )
        .await
        .unwrap();

    assert_eq!(
        result.content,
        format_numbered_view("big.log", &text, Some(lines - 2), Some(3)).unwrap()
    );
}

#[cfg(feature = "document-docx")]
// Covers: whole-file document reads must tell callers when extracted content is incomplete.
// Owner: read_file tool
#[tokio::test]
async fn reports_truncated_document_extraction() {
    let (_dir, ctx) = test_context();
    let path = ctx.cwd.join("large.docx");
    let body = "x".repeat(MAX_EXTRACTED_CHARACTERS + 1);
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file(
            "word/document.xml",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
    let xml = format!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>{body}</w:t></w:r></w:p></w:body></w:document>"#
    );
    writer.write_all(xml.as_bytes()).unwrap();
    fs::write(&path, writer.finish().unwrap().into_inner()).unwrap();

    let output = read_file_content(
        &path,
        "large.docx",
        None,
        None,
        UNBOUNDED,
        /*host_files*/ None,
        &SeenFiles::default(),
    )
    .await
    .unwrap();

    assert!(
        output
            .content
            .contains("Extraction notice: content was truncated at the output limit."),
        "{}",
        output.content
    );
    assert!(output.content.starts_with(&"x".repeat(64)));
}

// Covers: extraction warnings must reach the model alongside the body
// Owner: document rendering for read_file
#[test]
fn renders_document_warnings() {
    let content = render_extracted_document(&ExtractedDocument {
        name: "sample.docx".into(),
        mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document".into(),
        text: "Document body".into(),
        truncated: false,
        warnings: vec!["archive contains ignored entries".into()],
    });

    assert!(content.starts_with("Document body"), "{content}");
    assert!(
        content.contains("archive contains ignored entries"),
        "{content}"
    );
}

// Covers: zero and past-EOF windows fail with the exact bound instead of an empty read
// Owner: read_file tool
#[tokio::test]
async fn rejects_out_of_range_windows() {
    for (case, args, expected) in [
        (
            "offset past end",
            json!({"path": "sample.txt", "offset": 5}),
            "offset 5 is past the end of the file (2 line(s))",
        ),
        (
            "zero offset",
            json!({"path": "sample.txt", "offset": 0}),
            "offset must be greater than 0",
        ),
        (
            "zero limit",
            json!({"path": "sample.txt", "limit": 0}),
            "limit must be greater than 0",
        ),
    ] {
        let (_dir, ctx) = test_context();
        fs::write(ctx.cwd.join("sample.txt"), "one\ntwo\n").unwrap();

        let err = ReadFile.call(args, ctx, "call_1".into()).await.unwrap_err();

        assert_eq!(err.to_string(), expected, "{case}");
    }
}

#[tokio::test]
async fn rejects_documents_over_the_input_limit() {
    let (_dir, ctx) = test_context();
    let path = ctx.cwd.join("oversized.pdf");
    let file = fs::File::create(&path).unwrap();
    file.set_len(crate::document::MAX_DOCUMENT_INPUT_BYTES as u64 + 1)
        .unwrap();

    let error = match read_file_content(
        &path,
        "oversized.pdf",
        None,
        None,
        UNBOUNDED,
        /*host_files*/ None,
        &SeenFiles::default(),
    )
    .await
    {
        Ok(_) => panic!("oversized document unexpectedly succeeded"),
        Err(error) => error,
    };

    assert_eq!(
        error.to_string(),
        format!(
            "document '{}' is {} bytes; the input limit is {} bytes",
            path.display(),
            crate::document::MAX_DOCUMENT_INPUT_BYTES + 1,
            crate::document::MAX_DOCUMENT_INPUT_BYTES
        )
    );
}

// Covers: a host-served range read checks the file on disk first, so a file
// that is not UTF-8 text fails as it would locally instead of reaching the
// host, and a text file shows the window of the host's text.
// Owner: read_file routing, through host_files
#[tokio::test]
async fn host_served_range_reads_check_the_disk_kind_first() {
    use std::sync::Arc;

    use crate::host_files::{test_support::MemoryHost, HostTextFiles};

    let (_dir, ctx) = test_context();
    let binary = ctx.cwd.join("blob.bin");
    let text = ctx.cwd.join("notes.txt");
    fs::write(&binary, [0xFF, 0xFE]).unwrap();
    fs::write(&text, "on disk\n").unwrap();
    let host: Arc<dyn HostTextFiles> = Arc::new(MemoryHost::new(
        &ctx.cwd,
        &[(&binary, "buffer\n"), (&text, "one\ntwo\n")],
    ));
    let read = |path: std::path::PathBuf| {
        let host = Arc::clone(&host);
        async move {
            read_file_content(
                &path,
                "f",
                Some(2),
                Some(1),
                UNBOUNDED,
                Some(&host),
                &SeenFiles::default(),
            )
            .await
            .map(|output| output.content)
            .map_err(|error| error.to_string().contains("UTF-8"))
        }
    };

    assert_eq!(
        (read(binary.clone()).await, read(text.clone()).await),
        (
            Err(true),
            Ok(format_numbered_view("f", "one\ntwo\n", Some(2), Some(1)).unwrap())
        )
    );
}
