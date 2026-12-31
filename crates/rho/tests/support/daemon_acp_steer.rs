//! Steering the running turn of a daemon session Claude Code runs over ACP
//! v2, or Antigravity over v1, through the real binary and a scripted agent.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionNewQueried, SessionSteerQueried, SessionUnsteer},
    ContentBlock, ErrorCode, InputAnswer, PermissionMode, SessionCapability, SessionEvent,
    SessionId, SessionSteerParams, SessionSteerQuery, SessionUnsteerParams, SteerId, TurnId,
};

use super::{
    acp_sessions::{
        answer, fake_claude_journal, fake_claude_playing, journaled, new_claude_session,
        next_input, on_antigravity, prompt, Part,
    },
    queue::{keyed, queue_of, send},
    sessions::{
        fake_antigravity_journal, fake_antigravity_playing, settled_job, Follower, Sandbox,
    },
};

// Covers: a Claude Code session's first turn on an ACP v2 adapter offers
// steers as soon as its run met the adapter, and another session steers
// that turn with text and an image: the agent takes it mid-turn as a prompt
// carrying both, under a line naming the sender, a client attached across
// the turn sees it as sent, as a user message under the steer's id, the
// session's file saves it as sent between the prompt and the reply, and
// once the turn ended the steer cannot be withdrawn.
// Owner: daemon ACP steers (acp_steer.rs, acp_turns.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_steers_a_claude_turn_with_an_image_over_acp_v2() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_v2_steer.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    let sender = sandbox.new_session(&client).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    prompt(&client, &session, "Start.", &environment).await;
    // The turn waits for the steer, so it offers steers mid-turn.
    live.read_until(|event| match event {
        SessionEvent::Engine { capabilities, .. } => capabilities.iter().any(|status| {
            status.capability == SessionCapability::Steer && status.unavailable.is_none()
        }),
        _ => false,
    })
    .await;
    let image = ContentBlock::Image {
        mime_type: "image/png".to_owned(),
        data: "iVBORw0KGgo=".to_owned(),
    };
    let text = "Look at this.".to_owned();
    let turn = live
        .events
        .iter()
        .find_map(|(_, event)| match event {
            SessionEvent::State {
                turn: Some(turn), ..
            } => Some(turn.clone()),
            _ => None,
        })
        .expect("the turn was announced");
    let query = SessionSteerQuery::new(
        SessionSteerParams {
            session: session.clone(),
            text: text.clone(),
        },
        vec![image.clone()],
    )
    .sent_by(sender.clone());
    let stale = query.clone().with_expected_turn(TurnId::new("different"));
    let refused = client
        .request::<SessionSteerQueried>(&stale)
        .await
        .unwrap_err();
    assert_eq!(refused.error_code(), Some(ErrorCode::NotSteerable));
    let steer = client
        .request::<SessionSteerQueried>(&query.with_expected_turn(turn))
        .await
        .expect("the running turn takes the steer")
        .id;
    live.read_until(|event| matches!(event, SessionEvent::UserMessage { steer: Some(_), .. }))
        .await;
    let state = settled_job(&sandbox, &client, &session).await.state;
    let withdrawn = client
        .request::<SessionUnsteer>(&SessionUnsteerParams {
            session: session.clone(),
            id: steer.clone(),
        })
        .await
        .map(|answer| answer.outcome)
        .map_err(|error| error.error_code());
    let steers = |events: Vec<SessionEvent>| -> Vec<(Vec<ContentBlock>, Option<SteerId>)> {
        events
            .into_iter()
            .filter_map(|event| match event {
                SessionEvent::UserMessage { content, steer, .. } => Some((content, steer)),
                _ => None,
            })
            .collect()
    };
    let shown_live = steers(live.leave().await.into_iter().map(|(_, e)| e).collect());
    let saved = saved_conversation(&sandbox, &session);
    let prompted = journaled(
        &fake_claude_journal(&sandbox),
        "session/prompt",
        Part::Param("prompt"),
    );

    let person = |text: &str| ContentBlock::Text {
        text: text.to_owned(),
    };
    let steered = vec![person(&text), image.clone()];
    assert_eq!(
        (state, withdrawn, shown_live, saved, prompted),
        (
            rho_protocol::JobState::Completed,
            Err(Some(ErrorCode::NotSteerable)),
            vec![(vec![person("Start.")], None), (steered, Some(steer))],
            vec![
                "User: Start.".to_owned(),
                format!("User: {text} [image]"),
                "Assistant: rho-claude-v2-workingrho-claude-v2-steered".to_owned(),
            ],
            vec![
                serde_json::json!([{ "type": "text", "text": "Start." }]),
                serde_json::json!([
                    { "type": "text", "text": format!("[from session {sender}]\n{text}") },
                    { "type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo=" },
                ]),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a steer of a running Antigravity session, text and an image,
// reaches agy in that turn as a second prompt over ACP v1; the turn goes on
// after agy answered the first, and its one reply is saved whole, after the
// steer. Kills: a steer refused for want of ACP v2, and a turn that ends as
// the first prompt is answered.
// Owner: daemon ACP steers (acp_steer.rs, acp_turns.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_steer_joins_an_antigravity_turn_as_its_second_prompt() {
    let sandbox = Sandbox::new();
    let environment = fake_antigravity_playing(&sandbox, "session_steer.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = client
        .request::<SessionNewQueried>(&on_antigravity(
            &sandbox,
            environment.clone(),
            /*parent*/ None,
        ))
        .await
        .expect("the agent's session opens")
        .session;
    let prompts = || {
        journaled(
            &fake_antigravity_journal(&sandbox),
            "session/prompt",
            Part::Param("prompt"),
        )
    };
    prompt(&client, &session, "Start.", &environment).await;
    sandbox
        .poll_until("agy's first prompt", async || {
            (!prompts().is_empty()).then_some(())
        })
        .await;
    let image = ContentBlock::Image {
        mime_type: "image/png".to_owned(),
        data: "iVBORw0KGgo=".to_owned(),
    };
    client
        .request::<SessionSteerQueried>(&SessionSteerQuery::new(
            SessionSteerParams {
                session: session.clone(),
                text: "Look at this.".to_owned(),
            },
            vec![image],
        ))
        .await
        .expect("the running turn takes the steer");
    let state = settled_job(&sandbox, &client, &session).await.state;

    assert_eq!(
        (state, prompts(), saved_conversation(&sandbox, &session)),
        (
            rho_protocol::JobState::Completed,
            vec![
                serde_json::json!([{ "type": "text", "text": "Start." }]),
                serde_json::json!([
                    { "type": "text", "text": "Look at this." },
                    { "type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo=" },
                ]),
            ],
            vec![
                "User: Start.".to_owned(),
                "User: Look at this. [image]".to_owned(),
                "Assistant: rho-antigravity-working-steered".to_owned(),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a message the queue keeps for a Claude Code session's turn under
// way goes to the agent once: the turn shows it under a steer's id, it leaves
// the queue then, and no turn of its own follows.
// Sent again under its key, after a restart too, it answers as read.
// Kills: a kept message the agent took that runs again once the turn ended,
// or as its client sends it again.
// Owner: daemon session queue (`sessions/queue/joins.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_message_joins_a_claude_turn_once() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_v2_steer.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    prompt(&client, &session, "Start.", &environment).await;
    let mut query = keyed(&sandbox, &session, "Look at this.").steering();
    query.params.environment = environment;
    let (_, queued) = send(&client, query.clone()).await;
    live.read_until(|event| matches!(event, SessionEvent::UserMessage { steer: Some(_), .. }))
        .await;
    settled_job(&sandbox, &client, &session).await;
    let restarted = sandbox
        .rho("tool-call")
        .args(["daemon", "restart"])
        .status()
        .unwrap();
    assert!(
        restarted.success(),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
    let client = sandbox.connect().await;
    let (_, queued_again) = send(&client, query).await;
    settled_job(&sandbox, &client, &session).await;
    let prompted = journaled(
        &fake_claude_journal(&sandbox),
        "session/prompt",
        Part::Param("prompt"),
    );

    assert_eq!(
        (
            (queued, queued_again),
            prompted,
            queue_of(&sandbox, &session).await
        ),
        (
            (true, false),
            vec![
                serde_json::json!([{ "type": "text", "text": "Start." }]),
                serde_json::json!([{ "type": "text", "text": "Look at this." }]),
            ],
            None,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: a person approves the plan of a Claude Code session in Plan, whose
// turn goes on in Supervised: clients see that mode before the turn's next
// ask, and a steer whose sender may reach no mode above Plan is refused and
// never sent to the agent. Kills: a session that shows Plan until the turn
// ends, so that sender's message joins a turn that may act.
// Owner: daemon ACP turns (a plan exit's mode), the steer's mode cap.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_steer_held_to_plan_joins_no_claude_turn_that_left_plan_mode() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_v2_plan.json");
    sandbox.set_permission_mode("plan");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), /*after*/ None).await;
    prompt(&client, &session, "Plan it, then go.", &environment).await;
    let plan = next_input(&mut live).await;
    let approved = InputAnswer::ApprovePlan {
        mode: PermissionMode::Supervised,
        feedback: None,
    };
    answer(&client, &session, &plan, approved).await;
    // Only a turn that left plan mode asks a person for a command.
    let command = next_input(&mut live).await;
    let shown = live.events.iter().rev().find_map(|(_, event)| match event {
        SessionEvent::OptionsChanged { options } => Some(options.permission_mode.current),
        _ => None,
    });
    let steer = SessionSteerQuery::from(SessionSteerParams {
        session: session.clone(),
        text: "Look at this.".to_owned(),
    })
    .with_max_permission_mode(PermissionMode::Plan);
    let steered = client
        .request::<SessionSteerQueried>(&steer)
        .await
        .map_err(|error| error.error_code());
    answer(&client, &session, &command, InputAnswer::AllowOnce).await;
    let state = settled_job(&sandbox, &client, &session).await.state;
    let prompted = journaled(
        &fake_claude_journal(&sandbox),
        "session/prompt",
        Part::Param("prompt"),
    );

    assert_eq!(
        (steered, shown, prompted.len(), state),
        (
            Err(Some(ErrorCode::InvalidParams)),
            Some(PermissionMode::Supervised),
            1,
            rho_protocol::JobState::Completed,
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// How a Claude turn that fails got there.
#[derive(Clone, Copy, Debug)]
enum FailsAfter {
    /// The agent asked to leave plan mode and took the ask back.
    AskingToLeavePlan,
    /// The person approved its plan.
    LeavingPlan,
}

// Covers: a Claude Code session in Plan whose turn fails once the person
// approved its plan runs in the approved mode from then on, as a client that
// attaches after the turn sees, and still once a restart reopened the session
// from what it kept; one whose turn failed with no plan approved stays in
// Plan. Kills: a failed turn that forgets the approval, so the session shows
// one mode and runs its next turn in another.
// Owner: daemon ACP turns (a plan exit's mode).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_turn_that_fails_keeps_the_mode_an_approved_plan_moved_it_to() {
    for (fails, mode) in [
        (FailsAfter::AskingToLeavePlan, PermissionMode::Plan),
        (FailsAfter::LeavingPlan, PermissionMode::Supervised),
    ] {
        let sandbox = Sandbox::new();
        let script = sandbox.workspace.parent().unwrap().join("fails.json");
        std::fs::write(&script, failing_script(fails).to_string()).unwrap();
        let environment = fake_claude_playing(&sandbox, script.to_str().unwrap());
        sandbox.set_permission_mode("plan");
        let client = sandbox.start_daemon("tool-call").await;
        let session = new_claude_session(&sandbox, &client, environment.clone()).await;
        let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), /*after*/ None).await;
        prompt(&client, &session, "Plan it, then go.", &environment).await;
        if let FailsAfter::LeavingPlan = fails {
            let plan = next_input(&mut live).await;
            let approved = InputAnswer::ApprovePlan {
                mode: PermissionMode::Supervised,
                feedback: None,
            };
            answer(&client, &session, &plan, approved).await;
        }
        let state = settled_job(&sandbox, &client, &session).await.state;
        let (_, ended) = Follower::attach(&sandbox, &session, Vec::new(), /*after*/ None).await;
        let restarted = sandbox
            .rho("tool-call")
            .args(["daemon", "restart"])
            .status()
            .unwrap();
        assert!(restarted.success(), "rho daemon restart");
        let (_, reopened) = Follower::attach(&sandbox, &session, Vec::new(), /*after*/ None).await;

        assert_eq!(
            (
                state,
                ended.options.permission_mode.current,
                reopened.options.permission_mode.current,
            ),
            (rho_protocol::JobState::Failed, mode, mode),
            "{fails:?}, log:\n{}",
            sandbox.isolated.daemon_log()
        );
    }
}

/// What a `claude-agent-acp` plays whose one turn asks to leave plan mode
/// and fails, as `fails` says, as `session_v2_plan.json`'s asks.
fn failing_script(fails: FailsAfter) -> serde_json::Value {
    let mode = |value: &str| serde_json::json!({"value": value, "name": value});
    let ask = match fails {
        FailsAfter::AskingToLeavePlan => "withdrawn_permission",
        FailsAfter::LeavingPlan => "permission",
    };
    serde_json::json!({"turns": [], "v2": {
        "config_options": [{
            "configId": "mode", "name": "mode", "category": "mode", "type": "select",
            "currentValue": "default",
            "options": [mode("default"), mode("plan"), mode("bypassPermissions")],
        }],
        "turns": [[
            {"step": "running"},
            {"step": ask, "title": "Ready to code?", "call": {
                "toolCallId": "toolu_plan", "title": "Ready to code?", "kind": "switch_mode",
                "rawInput": {"plan": "Run the command"},
            }},
            {"step": "idle", "stop_reason": {
                "stopReason": "error",
                "error": {"code": -32603, "message": "stopped here"},
            }},
        ]],
    }})
}

/// Each message `session`'s file saved, in order, as its role, then its
/// text blocks and `[image]` for each image: the first save is a snapshot,
/// each later one a delta.
fn saved_conversation(sandbox: &Sandbox, session: &SessionId) -> Vec<String> {
    sandbox
        .session_records(session)
        .iter()
        .flat_map(|record| {
            let transition = &record["transition"];
            transition["snapshot"]["history"]
                .as_array()
                .or_else(|| transition["delta"]["appended_history"].as_array())
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|message| {
            let (role, blocks) = message.as_object()?.iter().next()?;
            let blocks: Vec<&str> = blocks
                .as_array()?
                .iter()
                .map(|block| block["Text"].as_str().unwrap_or("[image]"))
                .collect();
            Some(format!("{role}: {}", blocks.join(" ")))
        })
        .collect()
}
