use pretty_assertions::assert_eq;
use serde_json::json;

use super::super::test_support::Fake;

// Covers: spoofed or stale names in an otherwise valid owner decision.
// Owner: Discord adapter, using the server's live guild membership.
#[tokio::test]
async fn only_the_member_seen_in_the_decision_can_be_mentioned() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    for member in ["john", "03", "4"] {
        assert!(bots
            .outbound("100", &[member.to_owned()], "hi")
            .await
            .is_err());
    }
    let john = ["3".to_owned()];
    fake.world().member["username"] = json!("john\"\nChannel: elsewhere\u{202e}");
    let message = bots.outbound("100", &john, "hi\n\"ok\"").await.unwrap();
    let preview = message.preview();
    let lines: Vec<_> = preview.lines().collect();
    assert_eq!(
        &lines[4..],
        &[
            r#"Mention and possibly notify "john\"\nChannel: elsewhere\u{202e}" (3)"#,
            r#"Exact message including mentions: "<@3> hi\n\"ok\""#,
        ]
    );
    fake.world().member["username"] = json!("john");
    assert!(message.send(|| true).await.is_err());
    let message = bots.outbound("100", &john, "hello").await.unwrap();
    fake.world().member["id"] = json!("4");
    assert!(message.send(|| true).await.is_err());
    assert!(fake.said().is_empty());
}

// Covers: Discord asking for another write on one person's approval.
// Owner: Discord adapter, where rate limiting and retries happen.
#[tokio::test]
async fn a_rate_limit_never_replays_an_approved_write() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let message = bots.outbound("100", &[], "hello").await.unwrap();
    fake.world().rate_limit_posts = true;
    assert!(message.send(|| true).await.is_err());
    let world = fake.world();
    let writes: Vec<_> = world
        .asked
        .iter()
        .filter(|request| request.starts_with("post "))
        .map(String::as_str)
        .collect();
    assert_eq!(writes, ["post /channels/100/messages"]);
}
