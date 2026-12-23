use pretty_assertions::assert_eq;

use crate::{model::ImageContent, tool::ToolOutput};

use super::*;

// Covers: a completed failure delivers its images, such as the screenshots a
// script took before it failed.
// Owner: SDK output commitment; successful images are covered by tool_output_images.
#[test]
fn completed_failures_deliver_images() {
    let images = vec![ImageContent {
        data: "aW1hZ2U=".into(),
        mime_type: "image/png".into(),
    }];
    let completion = ToolCompletion::from_result(Ok(ToolOutput::text("result")
        .with_images(images.clone())
        .failed()));
    let mut history = Vec::new();
    CompletedToolOutput::commit_all(
        [CompletedToolOutput::new("tool", "call", &completion)],
        &mut history,
    );
    assert_eq!(
        history,
        vec![Message::ToolResult(
            ToolResult::failed("call", "result")
                .with_images(images)
                .into()
        )]
    );
}
