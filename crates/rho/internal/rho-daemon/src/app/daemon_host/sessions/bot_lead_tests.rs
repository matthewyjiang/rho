use std::sync::Arc;

use pretty_assertions::assert_eq;
use rho_protocol::{
    BotChannelLeadParams as Target, BotId, BotLevel, ContentBlock, ErrorCode, InputAnswer,
    SessionAnswerParams, SessionAnswerQuery, SessionEvent, SessionNewParams, SessionNewQuery,
};

use rho_sdk::{
    model::{ContentBlock as Block, ModelIdentity, ModelResponse, ToolCall},
    provider::{ScriptedProvider, ScriptedTurn},
};

use super::{parse_session, Sessions, LEAD_AGENT_ID};
use crate::app::daemon_host::{
    jobs::{JobRegistry, JobStore},
    sessions::{
        feed::ResumeFrom,
        handoff_test_support::run_on,
        test_sessions::{isolated_delete_home, load, prompt_from, prompts_shown, until, Load},
    },
    wire::session_to_wire,
};
use rho_bot::test_support::{Fake, CHANNEL, JOHN};
use rho_pull_requests::ScriptedForge;

// Covers: a handoff to a non-Git lead lost after private approval, delivered
// twice, or sent to a new worker instead of the designated session.
// Owner: daemon bot delivery.
#[tokio::test]
async fn the_existing_lead_receives_the_approved_channel_request_once() {
    let Some((sessions, bots, fake)) = fixture().await else {
        return;
    };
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
    let first = BotId::new(bots.id().to_string());
    let set = |bot_id, session| {
        sessions.channel_lead(Target::Set {
            bot_id,
            channel: CHANNEL.to_string(),
            session,
        })
    };
    let status = |bot_id| {
        sessions.channel_lead(Target::Status {
            bot_id,
            channel: CHANNEL.to_string(),
        })
    };
    assert!(serde_json::from_str::<Target>(r#"{"kind":"status","channel":"100"}"#).is_err());
    assert!(status(BotId::new(uuid::Uuid::new_v4().to_string()))
        .await
        .is_err());
    set(first.clone(), lead.clone()).await.unwrap();
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    let other = sessions
        .bots()
        .create(
            &rho_protocol::BotAddParams::new("Robin", rho_protocol::BotFace::default())
                .additional(),
        )
        .unwrap();
    fake.another_in_channel(&other).await;
    let second = BotId::new(other.id().to_string());
    assert_eq!(status(second.clone()).await.unwrap().session, None);
    let sibling = open(rho_protocol::IdleWake::Turn).await.unwrap().session;
    let other_id = parse_session(&sibling).unwrap();
    let other_lead = sessions.loaded().get(&other_id).cloned().unwrap();
    set(second.clone(), sibling.clone()).await.unwrap();
    assert_eq!(
        status(first.clone()).await.unwrap().session,
        Some(lead.clone())
    );
    assert_eq!(status(second.clone()).await.unwrap().session, Some(sibling));
    let other_chat = sessions.open_bot_chat(&other).await.unwrap();
    let request = "/compact investigate the missing shipment";
    for (id, decision) in [
        (201, InputAnswer::Deny { reason: None }),
        // The fake assigns 202 to the bot's reply to the first request.
        (203, InputAnswer::AllowOnce),
        (204, InputAnswer::AllowOnce),
    ] {
        Box::pin(crate::app::bot_tests::propose(&fake, &bots, id, request)).await;
        sessions.show_bot_approvals_now(&bots).await;
        sessions.show_bot_approvals_now(&other).await;
        let chat = sessions
            .loaded()
            .values()
            .find(|session| session.has_bot_approvals())
            .cloned()
            .unwrap();
        let asked = chat.feed.attach(ResumeFrom::default()).inputs;
        let answer = |answer| {
            SessionAnswerQuery::from(SessionAnswerParams {
                session: session_to_wire(chat.id.clone()),
                request: asked[0].id,
                answer,
            })
        };
        assert_ne!(session_to_wire(chat.id.clone()), other_chat);
        let wrong = SessionAnswerQuery::from(SessionAnswerParams {
            session: other_chat.clone(),
            request: asked[0].id,
            answer: InputAnswer::AllowOnce,
        });
        assert!(Box::pin(sessions.answer(wrong)).await.is_err());
        assert!(other.open_approvals().is_empty());
        let linked_send = InputAnswer::Answers {
            answers: [("send".to_owned(), vec![uuid::Uuid::new_v4().to_string()])].into(),
        };
        assert!(Box::pin(sessions.answer(answer(linked_send)))
            .await
            .is_err());
        assert_eq!(prompts_shown(&recipient), 0);
        if id == 203 {
            bots.set_lead(CHANNEL, /*lead*/ None).unwrap();
            assert!(Box::pin(sessions.answer(answer(decision))).await.is_err());
            assert_eq!(status(first.clone()).await.unwrap().session, None);
            assert_eq!(prompts_shown(&recipient), 0);
            assert_eq!(prompts_shown(&other_lead), 0);
            set(first.clone(), lead.clone()).await.unwrap();
            continue;
        }
        if id == 204 {
            sessions
                .channel_lead(Target::Remove {
                    bot_id: second.clone(),
                    channel: CHANNEL.to_string(),
                })
                .await
                .unwrap();
            assert_eq!(status(second.clone()).await.unwrap().session, None);
        }
        Box::pin(sessions.answer(answer(decision))).await.unwrap();
        assert!(Box::pin(sessions.answer(answer(InputAnswer::AllowOnce)))
            .await
            .is_err());
        bots.say_owed(CHANNEL).await.unwrap();
    }
    assert_eq!(
        fake.said(),
        ["Not approved.", "Request withdrawn.", "Message delivered."]
    );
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
    assert_eq!(prompts_shown(&other_lead), 0);
    assert_eq!(sessions.loaded().len(), 5);
    assert!(bots.works().is_empty());
    recipient.cancel_turn();
    assert!(recipient.feed.until_settled().await);
    fake.require_work_approval(&bots, /*required*/ false);
    Box::pin(crate::app::bot_tests::propose(
        &fake,
        &bots,
        210,
        "Check another shipment",
    ))
    .await;
    assert!(bots.open_approvals().is_empty());
    bots.set_lead(CHANNEL, /*lead*/ None).unwrap();
    sessions.show_bot_approvals_now(&bots).await;
    assert!(bots.requests(/*waiting*/ false).is_empty());
    assert_eq!(status(first.clone()).await.unwrap().session, None);
    assert_eq!(prompts_shown(&recipient), 1);
    assert_eq!(prompts_shown(&other_lead), 0);
    set(first.clone(), session_to_wire(other_id.clone()))
        .await
        .unwrap();
    Box::pin(crate::app::bot_tests::propose(
        &fake,
        &bots,
        211,
        "Please check the replacement shipment",
    ))
    .await;
    assert!(bots.open_approvals().is_empty());
    sessions.show_bot_approvals_now(&bots).await;
    until(|| prompts_shown(&other_lead) == 1, "no direct delivery").await;
    assert_eq!(prompts_shown(&recipient), 1);
    other_lead.cancel_turn();
}

async fn fixture() -> Option<(Arc<Sessions>, rho_bot::Bots, Fake)> {
    let home = isolated_delete_home()?;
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
    Some((sessions, bots, fake))
}

// Covers: direct messages dropped or reported as refused during a live turn.
// Owner: daemon delivery to the existing lead
#[tokio::test]
async fn overlap_busy_lead() {
    overlap(/*cancelling*/ false).await;
}

// Covers: an accepted message lost while a cancelled turn still owns the slot.
// Owner: daemon delivery to the existing lead
#[tokio::test]
async fn overlap_cancelling_lead() {
    overlap(/*cancelling*/ true).await;
}

async fn overlap(cancelling: bool) {
    let Some((sessions, bots, fake)) = fixture().await else {
        return;
    };
    let notes = tempfile::tempdir().unwrap();
    let recipient = designate(&sessions, &bots, notes.path()).await;
    let required = !cancelling;
    fake.require_work_approval(&bots, required);
    let chat = sessions.open_bot_chat(&bots).await.unwrap();
    // Reserve a real turn behind the engine so cancellation cannot settle it early.
    let engine = recipient.engine.try_lock().unwrap();
    start_task(&sessions, &recipient);
    if cancelling {
        recipient.cancel_turn();
    }
    assert_eq!(recipient.turn().cancel.is_cancelled(), cancelling);
    let task = "Send the lead the updated shipping address";
    Box::pin(crate::app::bot_tests::propose(&fake, &bots, 201, task)).await;
    Box::pin(sessions.show_bot_approvals_now(&bots)).await;
    if required {
        let owner = sessions
            .loaded()
            .get(&parse_session(&chat).unwrap())
            .cloned()
            .unwrap();
        let asks = owner.feed.attach(ResumeFrom::default()).inputs;
        assert_eq!(asks.len(), 1);
        let answer = SessionAnswerQuery::from(SessionAnswerParams {
            session: chat,
            request: asks[0].id,
            answer: InputAnswer::AllowOnce,
        });
        Box::pin(sessions.answer(answer)).await.unwrap();
    }
    assert_eq!(bots.requests(/*waiting*/ false).len(), 1);
    bots.say_owed(CHANNEL).await.unwrap();
    assert_eq!(fake.said(), ["Message queued."]);
    assert_eq!(recipient.turn().cancel.is_cancelled(), cancelling);
    if !cancelling {
        recipient.cancel_turn();
    }
    let dispatch = Box::pin(sessions.show_bot_approvals(&bots));
    tokio::select! {
        biased;
        () = dispatch=>panic!("dispatcher stopped"),
        () = async {
            drop(engine);
            until(|| bots.requests(/*waiting*/false).is_empty(),"no settlement wake").await;
        }=>{}
    }
    bots.say_owed(CHANNEL).await.unwrap();
    assert_eq!(fake.said(), ["Message queued.", "Message delivered."]);
    let count = || {
        recipient.feed.buffered_for_tests().iter().filter(|event|matches!(event, SessionEvent::UserMessage{content,..} if content.iter().any(|block|matches!(block,ContentBlock::Text{text} if text.contains(task))))).count()
    };
    until(|| count() == 1, "queued task was lost").await;
    Box::pin(sessions.show_bot_approvals_now(&bots)).await;
    assert_eq!(count(), 1);
    recipient.cancel_turn();
}

fn start_task(sessions: &Sessions, lead: &Arc<super::LoadedSession>) {
    sessions
        .start_bot_turn(lead, super::Asker::Other, /*key*/ None, || {
            Ok(Some(rho_bot::AskedTurn {
                prompt: "earlier task".to_owned(),
                images: Vec::new(),
                brings: None,
                origin: rho_protocol::MessageOrigin::discord(
                    "",
                    "Discord",
                    "",
                    Vec::new(),
                    /*older_left_out*/ false,
                ),
            }))
        })
        .unwrap()
        .expect("earlier turn was not admitted");
}

async fn designate(
    sessions: &Arc<Sessions>,
    bots: &rho_bot::Bots,
    notes: &std::path::Path,
) -> Arc<super::LoadedSession> {
    let lead = Box::pin(sessions.open_new(SessionNewQuery::from(SessionNewParams {
        cwd: notes.to_owned(),
        environment: Default::default(),
        agent: Some(LEAD_AGENT_ID.to_owned()),
        setup: rho_protocol::SessionSetup {
            idle_wake: rho_protocol::IdleWake::Turn,
            ..Default::default()
        },
        parent: None,
        grant: None,
        worktree: false,
    })))
    .await
    .unwrap()
    .session;
    let recipient = sessions
        .loaded()
        .get(&parse_session(&lead).unwrap())
        .cloned()
        .unwrap();
    sessions.check_lead(&lead).await.unwrap();
    bots.set_lead(CHANNEL, Some(lead)).unwrap();
    bots.set_level(CHANNEL, JOHN, BotLevel::Work).await.unwrap();
    recipient
}

// Covers: a settled, locked lead causing endless immediate dispatch wakes, including after closure.
// Owner: daemon lead availability
#[tokio::test]
async fn a_settled_lead_waits_for_its_engine_and_a_closed_one_never_dispatches() {
    use futures_util::FutureExt;
    let Some((sessions, bots, fake)) = fixture().await else {
        return;
    };
    let notes = tempfile::tempdir().unwrap();
    let lead = designate(&sessions, &bots, notes.path()).await;
    fake.require_work_approval(&bots, /*required*/ false);
    sessions.open_bot_chat(&bots).await.unwrap();
    Box::pin(crate::app::bot_tests::propose(&fake, &bots, 201, "check")).await;
    let lock = lead.engine.lock().await;
    assert_eq!(lead.feed.until_settled().now_or_never(), Some(true));
    let waiting = Box::pin(sessions.show_bot_approvals_now(&bots)).await;
    assert_eq!(waiting.len(), 1);
    assert!(waiting[0].available_for_lead().now_or_never().is_none());
    lead.feed.close(rho_protocol::DetachReason::DaemonStopping);
    drop(lock);
    assert!(Box::pin(sessions.show_bot_approvals_now(&bots))
        .await
        .is_empty());
    assert_eq!(prompts_shown(&lead), 0);
}

// Covers: an idle lead refused as busy while what follows its load holds its
// engine for a moment, or a designation that waits out a running turn.
// Owner: daemon lead designation
#[tokio::test]
async fn designating_a_lead_waits_for_its_engine_but_not_for_its_turn() {
    use futures_util::FutureExt;
    let Some((sessions, bots, _fake)) = fixture().await else {
        return;
    };
    let notes = tempfile::tempdir().unwrap();
    let lead = designate(&sessions, &bots, notes.path()).await;
    let id = session_to_wire(lead.id.clone());
    // An open guest link is no turn.
    lead.turn().guest = Some(rho_sdk::CancellationToken::new());
    let engine = lead.engine.lock().await;
    let mut checking = Box::pin(sessions.check_lead(&id));
    assert!(futures_util::poll!(&mut checking).is_pending());
    drop(engine);
    checking.await.unwrap();

    let _engine = lead.engine.lock().await;
    start_task(&sessions, &lead);
    let refused = sessions.check_lead(&id).now_or_never();
    let refused = refused.expect("waited for the turn").unwrap_err();
    assert_eq!(refused.error_code(), Some(ErrorCode::SessionBusy));
    lead.cancel_turn();
}

// Covers: an OFF request waiting indefinitely after the private chat could not open.
// Owner: daemon approval dispatcher
#[tokio::test]
async fn a_ready_request_survives_chat_open_failure() {
    let Some((sessions, bots, fake)) = fixture().await else {
        return;
    };
    let notes = tempfile::tempdir().unwrap();
    let lead = designate(&sessions, &bots, notes.path()).await;
    fake.require_work_approval(&bots, /*required*/ false);
    Box::pin(crate::app::bot_tests::propose(&fake, &bots, 201, "check")).await;
    let folder = bots.chat_folder();
    let aside = folder.with_extension("aside");
    std::fs::rename(&folder, &aside).unwrap();
    std::fs::write(&folder, "blocked").unwrap();
    assert!(sessions.open_bot_chat(&bots).await.is_err());
    tokio::time::pause();
    let mut dispatch = Box::pin(sessions.show_bot_approvals(&bots));
    assert!(futures_util::poll!(&mut dispatch).is_pending());
    std::fs::remove_file(&folder).unwrap();
    std::fs::rename(aside, folder).unwrap();
    tokio::select! {
        () = &mut dispatch => panic!("dispatcher stopped"),
        () = async {
            tokio::time::advance(std::time::Duration::from_secs(61)).await;
            tokio::time::resume();
            until(|| prompts_shown(&lead) == 1, "ready request stalled").await;
        } => {}
    }
    lead.cancel_turn();
}

// Covers: anything a lead writes reaching the channel but the one reply it
// sends on purpose: what it ends the channel's own turn with, what it writes to
// another session, and what follows the reply
// Owner: daemon delivery to the existing lead
#[tokio::test]
async fn only_the_reply_a_lead_sends_reaches_the_channel_and_only_once() {
    let Some((sessions, bots, fake)) = fixture().await else {
        return;
    };
    let notes = tempfile::tempdir().unwrap();
    let lead = designate(&sessions, &bots, notes.path()).await;
    fake.require_work_approval(&bots, /*required*/ false);
    sessions.open_bot_chat(&bots).await.unwrap();
    Box::pin(crate::app::bot_tests::propose(
        &fake,
        &bots,
        201,
        "check the shipment",
    ))
    .await;
    let request = bots.requests(/*waiting*/ false).remove(0).0;
    let says = |text: &str| vec![Block::Text(text.to_owned())];
    let replies = |call: &str, text: &str| {
        let arguments = serde_json::json!({
            "action": "reply", "reply_to": request.as_str(), "text": text,
        });
        let call = ToolCall::new(call.into(), "sessions".into(), arguments);
        vec![Block::ToolCall(call)]
    };
    let turns = [
        says("ordinary words to the channel's message"),
        says("ordinary words to another session"),
        replies("first", "It ships on Monday."),
        replies("second", "a second reply"),
        says("ordinary words after the reply"),
    ]
    .map(|blocks| ScriptedTurn::completed(ModelResponse::Assistant(blocks)));
    let model = ModelIdentity::new("scripted", "test", "model");
    run_on(&lead, ScriptedProvider::new(model, turns)).await;
    let root = tempfile::tempdir().unwrap();
    let other = load(&sessions, &root, Load::Saved).await;
    let shows = |text: &str| {
        let events = lead.feed.buffered_for_tests();
        serde_json::to_string(&events).unwrap().contains(text)
    };

    Box::pin(sessions.show_bot_approvals_now(&bots)).await;
    let first = || shows("ordinary words to the channel's message");
    until(first, "the lead didn't run").await;
    assert!(lead.feed.until_settled().await);
    assert!(bots.next_over(CHANNEL).unwrap().is_none());
    prompt_from(&sessions, &other, &lead).await;
    let second = || shows("ordinary words to another session");
    until(second, "the lead didn't run").await;
    assert!(lead.feed.until_settled().await);
    assert!(bots.next_over(CHANNEL).unwrap().is_none());

    prompt_from(&sessions, &other, &lead).await;
    let third = || shows("ordinary words after the reply");
    until(third, "the lead didn't run").await;
    assert!(lead.feed.until_settled().await);

    let mut over = bots.next_over(CHANNEL).unwrap().unwrap();
    let told = bots.read_over(CHANNEL, &mut over).await.unwrap().prompt;
    assert!(told.contains("It ships on Monday."), "{told}");
    for kept in ["ordinary words", "a second reply"] {
        assert!(!told.contains(kept), "{told}");
    }
    bots.say_owed(CHANNEL).await.unwrap();
    assert_eq!(fake.said(), ["Message delivered."]);
    assert!(bots
        .take_over_work(CHANNEL, &over, &bots.session_of(CHANNEL).unwrap().unwrap())
        .unwrap());
    assert!(bots.next_over(CHANNEL).unwrap().is_none());
}
