use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{ImageContent, ToolSpec},
    tool::{
        Tool, ToolAsset, ToolContext, ToolFuture, ToolInvocation, ToolMetadata, ToolOutput,
        ToolProgress,
    },
    ToolHost, ToolHostCall, ToolHostEvent,
};
use serde_json::json;

use super::super::{exposure::CodeModeSurface, tool::CodeModeTool, CODEMODE_TOOL_NAME};

/// A sibling that shows something besides text: it reports `progress`,
/// if any, then waits for `release`, as a `ui` call waits on its form, and
/// returns `output`.
struct ShowingTool {
    progress: Option<ToolMetadata>,
    release: Arc<tokio::sync::Notify>,
    output: ToolOutput,
}

impl Tool for ShowingTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "show".into(),
            description: "fixture sibling".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn call<'a>(&'a self, _invocation: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            if let Some(metadata) = &self.progress {
                context
                    .progress()
                    .send(ToolProgress::new("waiting").with_metadata(metadata.clone()))
                    .await;
                self.release.notified().await;
            }
            Ok(self.output.clone())
        })
    }
}

fn host(tool: ShowingTool) -> ToolHost {
    let surface = Arc::new(CodeModeSurface::default());
    surface.sync(&[Arc::new(tool) as Arc<dyn Tool>]);
    ToolHost::builder()
        .tool(CodeModeTool::new(surface))
        .build()
        .unwrap()
}

fn asset(media_type: &str) -> ToolAsset {
    ToolAsset::new(media_type, b"bytes".to_vec())
}

// Covers: every screenshot a script takes is in codemode's output, also when
// the script fails later, and the client still gets the last call's assets,
// which it finds by media type, not by tool name.
// Owner: codemode ToolHost output boundary.
#[tokio::test]
async fn nested_images_and_assets_reach_codemode_output() {
    let image = ImageContent {
        data: "aW1hZ2U=".into(),
        mime_type: "image/jpeg".into(),
    };
    let host = host(ShowingTool {
        progress: None,
        release: Arc::default(),
        output: ToolOutput::text("shot")
            .metadata(ToolMetadata::new().asset(asset("image/jpeg")))
            .with_images(vec![image.clone()]),
    });

    let shots = "call_tool(\"show\")\ncall_tool(\"show\")";
    for (script, failed) in [
        (shots.to_owned(), false),
        (format!("{shots}\nfail(\"boom\")"), true),
    ] {
        let output = host
            .invoke(ToolHostCall::new(
                CODEMODE_TOOL_NAME,
                json!({"script": script}),
            ))
            .await
            .unwrap();

        // Every screenshot reaches the model; clients show the last call's, as
        // they read one call's presentation.
        assert_eq!(
            (
                output.is_failure(),
                output.images(),
                output.presentation().assets()
            ),
            (
                failed,
                &[image.clone(), image.clone()][..],
                &[asset("image/jpeg")][..]
            )
        );
    }
}

// Covers: a form a nested call shows while it waits reaches codemode's
// progress before the call returns (clients show the surface from
// progress, so the person can act on it and end the wait), and stays in
// codemode's output.
// Owner: codemode ToolHost progress relay.
#[tokio::test]
async fn nested_progress_metadata_reaches_codemode_progress_while_waiting() {
    let release = Arc::new(tokio::sync::Notify::new());
    let surface = ToolMetadata::new().asset(asset("application/vnd.test-surface"));
    let host = host(ShowingTool {
        progress: Some(surface.clone()),
        release: release.clone(),
        output: ToolOutput::text("acted"),
    });
    let mut run = host
        .start(ToolHostCall::new(
            CODEMODE_TOOL_NAME,
            json!({"script": "result = call_tool(\"show\")[\"content\"]"}),
        ))
        .unwrap();

    let shown = tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            match run.next_event().await {
                Some(ToolHostEvent::Progress(progress))
                    if !progress.metadata().assets().is_empty() =>
                {
                    break progress.metadata().clone();
                }
                Some(_) => {}
                None => panic!("codemode ended before relaying the surface"),
            }
        }
    })
    .await
    .expect("the surface never reached codemode's progress");
    release.notify_one();
    let output = run.outcome().await.unwrap();

    assert_eq!(
        (shown.assets(), output.presentation().assets()),
        (surface.assets(), surface.assets())
    );
}
