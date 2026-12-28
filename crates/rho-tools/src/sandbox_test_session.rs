//! A command as a session runs it, for the tests of what a cancel leaves. A
//! session doesn't wait for the tool then, but drops its future.

use std::future::Future;

use rho_sdk::{
    model::{ContentBlock, ModelIdentity, ModelResponse, ToolCall, ToolSpec},
    provider::{ScriptedProvider, ScriptedTurn},
    tool::{Tool, ToolContext, ToolFuture, ToolInvocation},
    Error, Rho, SessionOptions, UserInput,
};

/// Calls [`super::run`] as the bot's tool does.
struct Shell(String);

impl Tool for Shell {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "shell".into(),
            description: String::new(),
            input_schema: serde_json::json!({"type": "object"}),
        }
    }

    fn call<'a>(&'a self, _: ToolInvocation, context: ToolContext) -> ToolFuture<'a> {
        Box::pin(async move {
            super::run(
                &self.0,
                Vec::new(),
                /*max_output_bytes*/ 64_000,
                context.cancellation(),
            )
            .await
        })
    }
}

/// Has a session run `command`, and cancels its turn once that has `started`.
pub(super) async fn cancel_once(started: impl Future<Output = ()>, command: String) {
    let call = ToolCall::new("call".into(), "shell".into(), serde_json::json!({}));
    let called = ModelResponse::Assistant(vec![ContentBlock::ToolCall(call)]);
    let model = ModelIdentity::new("test", "test", "test");
    let rho = Rho::builder()
        .provider(ScriptedProvider::new(
            model,
            [ScriptedTurn::completed(called)],
        ))
        .tool(Shell(command))
        .build()
        .unwrap();
    let session = rho.session(SessionOptions::default()).await.unwrap();
    let mut turn = session.start(UserInput::text("go")).await.unwrap();
    started.await;
    turn.cancel();
    let ended = turn.outcome().await;
    assert!(matches!(ended, Err(Error::Cancelled)), "{ended:?}");
}
