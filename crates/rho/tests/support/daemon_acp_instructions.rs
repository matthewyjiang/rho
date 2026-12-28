//! What rho tells the agent that runs a daemon session, and when: the
//! instructions travel as the system prompt the runtime takes, and a
//! runtime that keeps a resumed session's first one (Claude Code) gets a
//! change in the turn's prompt.

use pretty_assertions::assert_eq;
use serde_json::Value;

use rho_protocol::SessionEvent;

use super::{
    conversation, fake_antigravity_journal, fake_antigravity_playing, fake_claude_journal,
    fake_claude_playing, journaled, new_agent_session, new_claude_session, prompt, settled_job,
    tools::new_drawn_claude_session, Follower, Part, Sandbox,
};

/// Marks the user's `~/.rho/AGENTS.md`, which only rho reads.
const USER_RULE: &str = "user-rule-gamma";
/// Marks the project's AGENTS.md, which agy reads itself and Claude Code
/// reads only with project settings.
const PROJECT_RULE: &str = "project-rule-alpha";
const CHANGED_PROJECT_RULE: &str = "project-rule-bravo";

/// A sandbox whose user and project AGENTS.md files hold the rules.
fn with_rules() -> Sandbox {
    let sandbox = Sandbox::new();
    std::fs::write(
        sandbox.isolated.home.join(".rho/AGENTS.md"),
        format!("{USER_RULE}\n"),
    )
    .unwrap();
    std::fs::write(
        sandbox.workspace.join("AGENTS.md"),
        format!("{PROJECT_RULE}\n"),
    )
    .unwrap();
    sandbox
}

/// Which rules `text` carries.
fn rules(text: &str) -> Vec<&'static str> {
    [USER_RULE, PROJECT_RULE, CHANGED_PROJECT_RULE]
        .into_iter()
        .filter(|rule| text.contains(rule))
        .collect()
}

/// The text of each `session/prompt` the agent heard.
fn prompts(journal: &std::path::Path) -> Vec<String> {
    journaled(journal, "session/prompt", Part::Param("prompt"))
        .iter()
        .map(|blocks| {
            blocks
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|block| block["text"].as_str())
                .collect()
        })
        .collect()
}

/// The rules each session setup's `_meta` appended to the agent's system
/// prompt, at `pointer`, for `method`.
fn appended(journal: &std::path::Path, method: &str, pointer: &str) -> Vec<Vec<&'static str>> {
    journaled(journal, method, Part::Param("_meta"))
        .iter()
        .map(|meta| {
            rules(
                meta.pointer(pointer)
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            )
        })
        .collect()
}

// Covers: Claude Code, which keeps a resumed session's first system prompt
// and reads no project AGENTS.md in a Supervised session, gets both rules
// as the system prompt its session starts with; a later turn sends its
// prompt alone, until the project's file changes, when the turn's prompt
// carries the changed instructions once, ahead of the person's text, while
// clients show the person's text alone.
// Owner: daemon sessions on an external runtime (instructions).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_session_gets_rhos_instructions_and_their_changes() {
    let sandbox = with_rules();
    let environment = fake_claude_playing(&sandbox, "session_replies.json");
    sandbox.set_permission_mode("supervised");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    prompt(&client, &session, "First.", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    prompt(&client, &session, "Second.", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    std::fs::write(
        sandbox.workspace.join("AGENTS.md"),
        format!("{CHANGED_PROJECT_RULE}\n"),
    )
    .unwrap();
    prompt(&client, &session, "Third.", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    prompt(&client, &session, "Fourth.", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    let (mut follower, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }
    let shown: Vec<SessionEvent> = follower.leave().await.into_iter().map(|(_, e)| e).collect();
    let journal = fake_claude_journal(&sandbox);
    let prompts = prompts(&journal);
    let people: Vec<String> = conversation(&shown)
        .into_iter()
        .filter(|line| line.starts_with("person: "))
        .collect();

    assert_eq!(
        (
            appended(&journal, "session/new", "/systemPrompt/append"),
            prompts[..2].to_vec(),
            rules(&prompts[2]),
            prompts[2].ends_with("\n\nThird."),
            prompts[3].clone(),
            people,
        ),
        (
            vec![vec![USER_RULE, PROJECT_RULE]],
            vec!["First.".to_owned(), "Second.".to_owned()],
            vec![USER_RULE, CHANGED_PROJECT_RULE],
            true,
            "Fourth.".to_owned(),
            vec![
                "person: First.".to_owned(),
                "person: Second.".to_owned(),
                "person: Third.".to_owned(),
                "person: Fourth.".to_owned(),
            ],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: instructions a Claude Code session got in a prompt, since they
// changed after it started, go to the agent again in the turn that compacts
// the conversation holding them, once and whole, with how to use a served
// tool such as `ui`, while the ones it started with,
// which Claude Code keeps, do not; clients see rho's notices, live and
// replayed alike, and no message of the person's.
// Owner: daemon sessions on an external runtime (instructions).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_session_gets_changed_instructions_again_after_a_compaction() {
    let sandbox = with_rules();
    let environment = fake_claude_playing(&sandbox, "session_v2_answers.json");
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_drawn_claude_session(&sandbox, &client, environment.clone()).await;
    prompt(&client, &session, "First.", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    // The same agent, whose next turn compacts and waits to be steered.
    fake_claude_playing(&sandbox, "session_v2_compacts.json");
    std::fs::write(
        sandbox.isolated.home.join(".rho/AGENTS.md"),
        format!("{CHANGED_PROJECT_RULE}\n"),
    )
    .unwrap();
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    prompt(&client, &session, "Second.", &environment).await;
    // That it compacted, then that rho told it its instructions again.
    for _ in 0..2 {
        live.read_until(|event| matches!(event, SessionEvent::Notice { .. }))
            .await;
    }
    settled_job(&sandbox, &client, &session).await;
    let live = shown(live.leave().await);
    let (mut follower, attached) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    for _ in 0..attached.replay_events {
        follower.read_until(|_| true).await;
    }
    let replayed = shown(follower.leave().await);
    let prompts = prompts(&fake_claude_journal(&sandbox));
    // All that the second turn's prompt held but the person's text.
    let changed = prompts[1].strip_suffix("\n\nSecond.").unwrap_or_default();
    let person = |text: &str| {
        let text = text.to_owned();
        format!("{:?}", [rho_protocol::ContentBlock::Text { text }])
    };
    let notice = || "notice".to_owned();
    let expected = vec![person("First."), person("Second."), notice(), notice()];

    assert_eq!(
        (
            prompts
                .iter()
                .map(|text| text.contains(CHANGED_PROJECT_RULE))
                .collect::<Vec<_>>(),
            changed.contains("mcp__rho__ui"),
            prompts[2].contains(changed),
            live,
            replayed,
        ),
        (
            vec![false, true, true],
            true,
            true,
            expected.clone(),
            expected
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

/// Each message of the person's in `events`, and each notice.
fn shown<C>(events: Vec<(C, SessionEvent)>) -> Vec<String> {
    events
        .into_iter()
        .filter_map(|(_, event)| match event {
            SessionEvent::UserMessage { content, .. } => Some(format!("{content:?}")),
            SessionEvent::Notice { .. } => Some("notice".to_owned()),
            _ => None,
        })
        .collect()
}

// Covers: a Claude Code session whose user's AGENTS.md is there but cannot be
// read tells the person so in each turn that runs without it, and still gives
// the agent the project's.
// Owner: daemon sessions on an external runtime (instructions).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_claude_session_says_which_instructions_it_could_not_read() {
    let sandbox = with_rules();
    let unread = sandbox.isolated.home.join(".rho/AGENTS.md");
    // Not text, which fails to read on every system.
    std::fs::write(&unread, b"\xff").unwrap();
    let environment = fake_claude_playing(&sandbox, "session_replies.json");
    sandbox.set_permission_mode("supervised");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_claude_session(&sandbox, &client, environment.clone()).await;
    let (mut live, _) = Follower::attach(&sandbox, &session, Vec::new(), None).await;
    // Other notices come too, such as that nothing could title the session.
    let names_it = |event: &SessionEvent| matches!(event, SessionEvent::Notice { text } if text.contains("AGENTS.md"));
    for text in ["First.", "Second."] {
        prompt(&client, &session, text, &environment).await;
        live.read_until(names_it).await;
        settled_job(&sandbox, &client, &session).await;
    }
    let told = live
        .leave()
        .await
        .into_iter()
        .filter(|(_, event)| names_it(event))
        .count();

    assert_eq!(
        (
            told,
            appended(
                &fake_claude_journal(&sandbox),
                "session/new",
                "/systemPrompt/append"
            ),
        ),
        (2, vec![vec![PROJECT_RULE]]),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}

// Covers: agy, which reads the project's AGENTS.md itself and takes a
// reopened session's system prompt anew, gets the user's rule as the system
// prompt of every setup, new, resumed or, where it only loads sessions,
// loaded, and each prompt alone.
// Owner: daemon sessions on an external runtime (instructions).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_antigravity_session_gets_rhos_instructions_each_turn() {
    for (script, reopens_with) in [
        ("session.json", "session/resume"),
        ("session_load.json", "session/load"),
    ] {
        gets_rhos_instructions_each_turn(script, reopens_with).await;
    }
}

/// Two turns on an agent that plays `script` and reopens its session with
/// `reopens_with`.
async fn gets_rhos_instructions_each_turn(script: &str, reopens_with: &str) {
    let sandbox = with_rules();
    let environment = fake_antigravity_playing(&sandbox, script);
    sandbox.set_permission_mode("bypass");
    let client = sandbox.start_daemon("tool-call").await;
    let session = new_agent_session(&sandbox, &client, environment.clone()).await;
    prompt(&client, &session, "First.", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    prompt(&client, &session, "Second.", &environment).await;
    settled_job(&sandbox, &client, &session).await;
    let journal = fake_antigravity_journal(&sandbox);
    let pointer = "/antigravity/systemPrompt/append";

    assert_eq!(
        (
            appended(&journal, "session/new", pointer),
            appended(&journal, reopens_with, pointer),
            prompts(&journal),
        ),
        (
            vec![vec![USER_RULE]],
            vec![vec![USER_RULE]],
            vec!["First.".to_owned(), "Second.".to_owned()],
        ),
        "log:\n{}",
        sandbox.isolated.daemon_log()
    );
}
