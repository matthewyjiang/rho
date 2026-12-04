//! Steering the running turn of a daemon session Claude Code runs over ACP
//! v2, through the real binary and a scripted `claude-agent-acp`.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{SessionSteerQueried, SessionUnsteer},
    ContentBlock, ErrorCode, SessionCapability, SessionEvent, SessionSteerParams,
    SessionSteerQuery, SessionUnsteerParams, SteerId,
};

use super::{
    acp_sessions::{
        fake_claude_journal, fake_claude_playing, journaled, new_claude_session, prompt, Part,
    },
    sessions::{settled_job, Follower, Sandbox},
};

// Covers: a Claude Code session's first turn on an ACP v2 adapter offers
// steers as soon as its run met the adapter, and a person steers that turn
// with text and an image: the agent takes it mid-turn as a prompt carrying
// both, a client attached across the turn sees it as a user message under
// the steer's id, and once the turn ended the steer cannot be withdrawn.
// Owner: daemon ACP steers (acp_steer.rs, acp_turns.rs).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_steers_a_claude_turn_with_an_image_over_acp_v2() {
    let sandbox = Sandbox::new();
    let environment = fake_claude_playing(&sandbox, "session_v2_steer.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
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
    let steer = client
        .request::<SessionSteerQueried>(&SessionSteerQuery::new(
            SessionSteerParams {
                session: session.clone(),
                text: text.clone(),
            },
            vec![image.clone()],
        ))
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
        (state, withdrawn, shown_live, prompted),
        (
            rho_protocol::JobState::Completed,
            Err(Some(ErrorCode::NotSteerable)),
            vec![(vec![person("Start.")], None), (steered, Some(steer))],
            vec![
                serde_json::json!([{ "type": "text", "text": "Start." }]),
                serde_json::json!([
                    { "type": "text", "text": text },
                    { "type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo=" },
                ]),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
