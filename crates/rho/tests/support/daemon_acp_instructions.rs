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
    Follower, Part, Sandbox,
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
