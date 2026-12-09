use std::{borrow::Cow, sync::Arc};

use pretty_assertions::assert_eq;
use serde_json::json;

use super::{TextFilter, ToolTextFilter};
use crate::tool::{
    ProcessResult, ToolError, ToolErrorKind, ToolFileChange, ToolMetadata, ToolOutput, ToolProgress,
};

struct Mask;

impl ToolTextFilter for Mask {
    fn filter<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if text.contains("s3cr3t") {
            Cow::Owned(text.replace("s3cr3t", "[masked]"))
        } else {
            Cow::Borrowed(text)
        }
    }
}

/// Every text field a tool can fill, with `value` in each.
fn metadata(value: &str) -> ToolMetadata {
    ToolMetadata::new()
        .command_summary(format!("run {value}"))
        .command_line(format!("echo {value}"))
        .url(format!("https://example.test/?k={value}"))
        .diff(format!("+{value}"))
        .file_change(ToolFileChange::modified(
            "/w/.env",
            format!("OLD={value}"),
            format!("NEW={value}"),
        ))
        .presentation_notice(format!("printed {value}"))
        .affected_path("/w/.env")
}

fn output(value: &str) -> ToolOutput {
    ToolOutput::text(format!("out {value}"))
        .metadata(metadata(value))
        .with_structured_content(json!({ value: [value, 1, true, null] }))
        .with_process_result(ProcessResult::new(
            Some(0),
            format!("stdout {value}"),
            format!("stderr {value}"),
        ))
}

// Covers: the filter reaches every text field of a result, progress update,
// and error, keys of structured content included, and leaves the rest as is.
// Owner: SDK tool text types. The runtime wiring is covered by
// tests/tool_text_filter.rs.
#[test]
fn filter_rewrites_every_text_field_and_nothing_else() {
    let filter = TextFilter::new(Arc::new(Mask));
    assert_eq!(filter.result(Ok(output("s3cr3t"))), Ok(output("[masked]")));
    assert_eq!(
        filter.result(Err(ToolError::new(ToolErrorKind::Execution, "bad s3cr3t"))),
        Err(ToolError::new(ToolErrorKind::Execution, "bad [masked]"))
    );
    assert_eq!(
        ToolProgress::new("tail s3cr3t")
            .units(1, 2)
            .with_metadata(metadata("s3cr3t"))
            .filter_text(&filter),
        ToolProgress::new("tail [masked]")
            .units(1, 2)
            .with_metadata(metadata("[masked]"))
    );
}
