use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{
    BotLevel, ContentBlock, InputAnswer, SessionAnswerParams, SessionAnswerQuery, SessionEvent,
    SessionNewParams, SessionNewQuery,
};

use super::{parse_session, Sessions, LEAD_AGENT_ID};
use crate::app::{
    bot::test_support::{Fake, CHANNEL, JOHN},
    daemon_host::{
        jobs::{JobRegistry, JobStore},
        sessions::{
            feed::ResumeFrom,
            test_sessions::{isolated_delete_home, prompts_shown, until},
        },
        wire::session_to_wire,
    },
    pull_requests::ScriptedForge,
};

// Covers: a handoff to a non-Git lead lost after private approval, delivered
// twice, or sent to a new worker instead of the designated session.
// Owner: daemon bot delivery.
#[tokio::test]
async fn the_existing_lead_receives_the_approved_channel_request_once() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    std::fs::create_dir_all(home.join("sessions")).unwrap();
    std::fs::write(
        home.join("config.toml"),
        r#"
        web_search.mode = "off"
        [model]
        provider = "fake"
        model = "m"
        auth = "none"
        [providers.custom.fake]
        base_url = "http://127.0.0.1:9/v1"
    "#,
    )
    .unwrap();
    let fake = Fake::start_in(home.clone()).await;
    let bots = fake.in_channel().await;
    let jobs = Arc::new(JobRegistry::open(JobStore::open(&home).unwrap()));
    let sessions = Sessions::with_bot(jobs, &home, ScriptedForge::new(), bots.clone());
    let notes = tempfile::tempdir().unwrap();
    let open = |idle_wake| {
        sessions.open_new(SessionNewQuery::from(SessionNewParams {
            cwd: notes.path().to_owned(),
            environment: Default::default(),
            agent: Some(LEAD_AGENT_ID.to_owned()),
            setup: rho_protocol::SessionSetup {
                idle_wake,
                ..Default::default()
            },
            parent: None,
            grant: None,
            worktree: false,
        }))
    };
    let opted_out = open(rho_protocol::IdleWake::Never).await.unwrap();
    assert!(sessions.check_lead(&opted_out.session).await.is_err());
    let lead = open(rho_protocol::IdleWake::Turn).await.unwrap().session;
    sessions.check_lead(&lead).await.unwrap();
    let id = parse_session(&lead).unwrap();
    let recipient = sessions.loaded().get(&id).cloned().unwrap();
    bots.set_lead(CHANNEL, Some(lead)).unwrap();
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    let request = "/compact investigate the missing shipment";
    for (id, decision) in [
        (201, InputAnswer::Deny { reason: None }),
        // The fake assigns 202 to the bot's reply to the first request.
        (203, InputAnswer::AllowOnce),
    ] {
        fake.handoff(&bots, id, request);
        let chat = || {
            sessions
                .loaded()
                .values()
                .find(|session| session.has_bot_approvals())
                .cloned()
        };
        tokio::select! {
            () = sessions.show_bot_approvals(&bots) => panic!("it stopped asking"),
            () = until(|| chat().is_some(), "no private approval") => {}
        }
        let chat = chat().unwrap();
        let asked = chat.feed.attach(ResumeFrom::default()).inputs;
        let answer = |answer| {
            SessionAnswerQuery::from(SessionAnswerParams {
                session: session_to_wire(chat.id.clone()),
                request: asked[0].id,
                answer,
            })
        };
        let linked_send = InputAnswer::Answers {
            answers: [("send".to_owned(), vec![uuid::Uuid::new_v4().to_string()])].into(),
        };
        assert!(Box::pin(sessions.answer(answer(linked_send)))
            .await
            .is_err());
        assert_eq!(prompts_shown(&recipient), 0);
        Box::pin(sessions.answer(answer(decision))).await.unwrap();
        assert!(Box::pin(sessions.answer(answer(InputAnswer::AllowOnce)))
            .await
            .is_err());
        bots.say_owed(CHANNEL).await.unwrap();
    }
    assert_eq!(fake.said(), ["Not approved.", "Message delivered."]);
    until(|| prompts_shown(&recipient) > 0, "nothing reached the lead").await;
    let events = recipient.feed.buffered_for_tests();
    let mut prompts = events.iter().filter_map(|event| match event {
        SessionEvent::UserMessage { content, .. } => Some(content),
        _ => None,
    });
    assert!(prompts
        .next()
        .unwrap()
        .iter()
        .any(|block| matches!(block, ContentBlock::Text { text } if text.contains(request))));
    assert_eq!(prompts.next(), None);
    assert_eq!(sessions.loaded().len(), 3);
    assert!(bots.works().is_empty());
    recipient.cancel_turn();
}
