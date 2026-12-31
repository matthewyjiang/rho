use std::{sync::Arc, time::SystemTime};

use pretty_assertions::assert_eq;
use rho_protocol::{SessionChange, SessionConfigureParams, SessionEvent};
use rho_sdk::{
    model::{ContentBlock, ModelIdentity, ModelRequest, ModelResponse},
    provider::{ModelProvider, ProviderFuture, ProviderTurnContext},
};
use tempfile::TempDir;
use tokio::sync::mpsc;

use super::{
    handoff_test_support::{prompt, sessions_in},
    test_sessions::{load_on, Load},
};
use crate::app::daemon_host::wire::session_to_wire;

struct ExpiringProvider(mpsc::UnboundedSender<bool>);

impl ModelProvider for ExpiringProvider {
    fn identity(&self) -> ModelIdentity {
        ModelIdentity::new("openai", "openai-responses", "gpt-6.3-astra")
    }

    fn send_turn<'a>(&'a self, _: ModelRequest<'a>) -> ProviderFuture<'a> {
        panic!("conversation requests must stream")
    }

    fn send_turn_stream<'a>(
        &'a self,
        request: ModelRequest<'a>,
        context: ProviderTurnContext,
    ) -> ProviderFuture<'a> {
        Box::pin(async move {
            self.0
                .send(context.options.persistent_reasoning().is_some())
                .unwrap();
            if let Some(turn) = context.persistent_reasoning {
                turn.shorten_to(SystemTime::UNIX_EPOCH);
                request.cancellation.cancelled().await;
            }
            Ok(ModelResponse::Assistant(vec![ContentBlock::Text(
                "done".into(),
            )]))
        })
    }
}

// Covers: a shorter cutoff must cancel a stalled run and hold idle delivery;
// the attached client can return to ordinary reasoning without saving settings.
// Owner: daemon prompt admission, deadline guard and session feed.
#[tokio::test]
async fn persistent_expiry_holds_wake_until_a_new_prompt() {
    let (root, home) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let sessions = sessions_in(&home);
    let (calls, mut observed) = mpsc::unbounded_channel();
    let session = load_on(
        &sessions,
        &root,
        Load::Saved,
        Arc::new(ExpiringProvider(calls)),
    )
    .await;
    let configure = |enabled| SessionConfigureParams {
        session: session_to_wire(session.id.clone()),
        change: SessionChange::PersistentReasoning { enabled },
    };
    sessions.configure(configure(true)).await.unwrap();
    let reset = session.feed.reset_replay_for_tests();
    assert!(reset.contains(&SessionEvent::PersistentReasoning {
        enabled: Some(true)
    }));
    prompt(&sessions, &session, "start").await;
    assert!(session.wake_held());
    assert_eq!(observed.try_recv(), Ok(true));
    sessions.configure(configure(false)).await.unwrap();
    assert_eq!(prompt(&sessions, &session, "finish").await, None);
    assert_eq!(observed.try_recv(), Ok(false));
    assert!(!session.wake_held());
    let engine = session.engine.try_lock().unwrap();
    let runtime = engine.as_ref().unwrap().as_rho().unwrap();
    assert!(!runtime.keeps_settings_for_tests());
}
