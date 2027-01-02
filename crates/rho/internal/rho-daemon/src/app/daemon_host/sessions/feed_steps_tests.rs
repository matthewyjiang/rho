use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    self as wire, methods::SessionAttachQueried, SessionEvent, SessionEventEnvelope,
};
use rho_sdk::{
    model::{ContentBlock, ModelEvent, ModelIdentity, ModelRequest, ModelResponse, ToolCall},
    provider::{ModelProvider, ProviderFuture, ProviderTurnContext},
};
use tokio::sync::Notify;

use crate::app::daemon_host::{
    sessions::{
        feed::tests::asked,
        handoff_test_support::{model, prompt, sessions_in},
        test_connection::connected,
        test_sessions::{load_on, Load, TEST_BUDGET},
    },
    wire::session_to_wire,
};

#[derive(Default)]
struct PausedReply {
    step: AtomicUsize,
    finish: Notify,
}

impl ModelProvider for PausedReply {
    fn identity(&self) -> ModelIdentity {
        model("model")
    }

    fn send_turn<'a>(&'a self, _: ModelRequest<'a>) -> ProviderFuture<'a> {
        unreachable!("turns stream")
    }

    fn send_turn_stream<'a>(
        &'a self,
        _: ModelRequest<'a>,
        context: ProviderTurnContext,
    ) -> ProviderFuture<'a> {
        Box::pin(async move {
            let step = self.step.fetch_add(1, Ordering::Relaxed) + 1;
            let text = format!("reply {step}");
            context
                .events
                .send(ModelEvent::OutputDelta(text.clone()))
                .await?;
            let mut blocks = vec![ContentBlock::Text(text)];
            if step == 4 {
                self.finish.notified().await;
            } else {
                blocks.push(ContentBlock::ToolCall(ToolCall::new(
                    format!("call{step}"),
                    "read_file".into(),
                    serde_json::json!({"path":"missing"}),
                )));
            }
            Ok(ModelResponse::Assistant(blocks))
        })
    }
}

async fn next(events: &mut wire::Notifications) -> SessionEventEnvelope {
    let Some(wire::DaemonNotification::SessionEventEnvelope(event)) = events.recv().await else {
        panic!("expected a session event")
    };
    event
}

fn text(event: &SessionEvent) -> Option<&str> {
    match event {
        SessionEvent::AgentMessageChunk { text, .. } => Some(text),
        _ => None,
    }
}

// Covers: resetting inside a turn sends its entire prefix, loses it from history,
// or changes the numbered events seen live and after a cursor reconnect.
// Owner: daemon session attach.
#[tokio::test]
async fn a_running_turn_pages_saved_steps_but_resumes_every_live_event() {
    let root = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let sessions = sessions_in(&home);
    let provider = Arc::new(PausedReply::default());
    let session = load_on(&sessions, &root, Load::Saved, provider.clone()).await;
    let (client, mut events) = connected(&sessions).await;
    let mut query = wire::SessionAttachQuery::from(wire::SessionAttachParams {
        session: session_to_wire(session.id.clone()),
        environment: Default::default(),
        setup: Default::default(),
        after: None,
    });
    let first = client
        .request::<SessionAttachQueried>(&query)
        .await
        .unwrap()
        .response;
    for _ in 0..first.replay_events {
        next(&mut events).await;
    }
    let check = async {
        let mut live = Vec::new();
        loop {
            let event = next(&mut events).await;
            let paused = text(&event.params.event) == Some("reply 4");
            assert_eq!(event.after_entry, None);
            live.push(event);
            if paused {
                break;
            }
        }
        assert_eq!(
            live.iter()
                .filter_map(|e| text(&e.params.event))
                .collect::<Vec<_>>(),
            ["reply 1", "reply 2", "reply 3", "reply 4"]
        );
        query.window = Some(wire::ReplayWindow::new(1));
        query.params.after = Some(wire::Cursor {
            stream: first.stream,
            seq: live[0].params.seq,
        });
        let resumed = client
            .request::<SessionAttachQueried>(&query)
            .await
            .unwrap();
        assert_eq!(resumed.response.replay, wire::Replay::Tail);
        assert_eq!(resumed.response.replay_events, (live.len() - 1) as u64);
        for expected in &live[1..] {
            assert_eq!(&next(&mut events).await, expected);
        }
        query.params.after = None;
        let reset = client
            .request::<SessionAttachQueried>(&query)
            .await
            .unwrap();
        let earlier = reset
            .earlier
            .expect("older steps are pageable before the turn ends");
        let page = session
            .feed
            .history(&asked(&earlier, u64::MAX))
            .unwrap()
            .render();
        let mut replies = Vec::new();
        for _ in 0..reset.response.replay_events {
            let event = next(&mut events).await;
            replies.extend(text(&event.params.event).map(str::to_owned));
        }
        assert_eq!(
            page.events
                .iter()
                .filter_map(|e| text(&e.event))
                .collect::<Vec<_>>(),
            ["reply 1"]
        );
        assert_eq!(replies, ["reply 2", "reply 3", "reply 4"]);
        provider.finish.notify_one();
    };
    tokio::time::timeout(TEST_BUDGET, async {
        tokio::join!(prompt(&sessions, &session, "start"), check)
    })
    .await
    .unwrap();
    let saved = session.feed.reset_replay_for_tests();
    assert_eq!(
        saved.iter().filter_map(text).collect::<Vec<_>>(),
        ["reply 1", "reply 2", "reply 3", "reply 4"]
    );
}
