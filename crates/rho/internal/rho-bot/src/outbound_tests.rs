use pretty_assertions::assert_eq;
use serde_json::json;

use super::super::{
    removal::Part,
    test_support::{Fake, CHANNEL},
};

// Covers: spoofed or stale names in an otherwise valid owner decision, a bot
// shown as a person, and a refusal that doesn't say which member it is about.
// Owner: Discord adapter, using the server's live guild membership.
#[tokio::test]
async fn only_the_member_seen_in_the_decision_can_be_mentioned() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    for member in ["john", "03"] {
        assert!(bots
            .outbound("100", &[member.to_owned()], "hi", &|| true)
            .await
            .is_err());
    }
    // One who isn't on the server, and the bot itself.
    for member in ["4004", "2"] {
        let mentions = ["3", "8", member].map(str::to_owned);
        let refused = bots.outbound("100", &mentions, "hi", &|| true).await;
        let why = refused.err().unwrap();
        let numbers = why.split(|c: char| !c.is_ascii_digit());
        let named: Vec<_> = numbers.filter(|number| !number.is_empty()).collect();
        assert_eq!(named, [member], "{why}");
    }
    let john = ["3".to_owned()];
    let both = ["3", "8"].map(str::to_owned);
    fake.world().member["username"] = json!("john\"\nChannel: elsewhere\u{202e}");
    let message = bots
        .outbound("100", &both, "hi   there\n\"ok\"", &|| true)
        .await
        .unwrap();
    let preview = message.preview();
    let lines: Vec<_> = preview.lines().collect();
    assert_eq!(
        &lines[4..],
        &[
            r#"Mention and possibly notify "john\"\nChannel:␠elsewhere\u{202e}" (3)"#,
            r#"Mention and possibly notify bot "robot" (8)"#,
            r#"Exact message including mentions: "<@3>␠<@8>␠hi␠␠␠there\n\"ok\"""#,
        ]
    );
    fake.world().member["username"] = json!("john");
    assert!(message.send(|| true).await.is_err());
    let message = bots
        .outbound("100", &john, "hello", &|| true)
        .await
        .unwrap();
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
    let message = bots.outbound("100", &[], "hello", &|| true).await.unwrap();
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

// Covers: a stale approval following an unlink/relink or a revoked turn.
// Owner: the linked route, including its identity across record changes.
#[tokio::test]
async fn the_same_channel_id_does_not_restore_an_approval() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let stale = bots.outbound("100", &[], "hi", &|| true).await.unwrap();
    fake.remove(&bots, Part::Channel(CHANNEL)).await;
    bots.add_channel(CHANNEL).await.unwrap();
    fake.read(&bots).await;
    assert!(stale.send(|| true).await.is_err());
    let fresh = bots.outbound("100", &[], "hi", &|| true).await.unwrap();
    fake.world().asked.clear();
    assert!(fresh.send(|| false).await.is_err());
    assert!(bots.outbound("100", &[], "hi", &|| false).await.is_err());
    assert!(fake.world().asked.is_empty());
    assert!(fake.said().is_empty());
}

// Covers: an accepted post whose receipt cannot establish a message link.
// Owner: Discord delivery, distinguishing acceptance from confirmation.
#[tokio::test]
async fn an_unconfirmed_write_neither_claims_success_nor_retries() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    let post = bots.outbound("100", &[], "hi", &|| true).await.unwrap();
    fake.world().lose_receipt = true;
    assert!(post.send(|| true).await.is_err());
    assert_eq!(fake.said(), ["hi"]);
    assert_eq!(
        fake.world()
            .asked
            .iter()
            .filter(|request| request.starts_with("post "))
            .count(),
        1
    );
}

// Covers: a post going out under a choice the owner has changed since, or
// lost to one that is not about posts.
// Owner: the linked route, up to its write.
#[tokio::test]
async fn a_changed_post_approval_ends_what_was_prepared() {
    let fake = Fake::start().await;
    let bots = fake.in_channel().await;
    for required in [false, true] {
        let stale = bots.outbound("100", &[], "stale", &|| true).await.unwrap();
        assert_ne!(stale.needs_approval(), required);
        fake.require_post_approval(&bots, required);
        let why = stale.send(|| true).await.unwrap_err();
        assert!(why.starts_with(super::APPROVAL_CHANGED));
    }
    assert!(fake.said().is_empty());
    let post = bots.outbound("100", &[], "hi", &|| true).await.unwrap();
    fake.require_work_approval(&bots, /*required*/ false);
    assert!(post.needs_approval());
    post.send(|| true).await.unwrap();
    assert_eq!(fake.said(), ["hi"]);
}
