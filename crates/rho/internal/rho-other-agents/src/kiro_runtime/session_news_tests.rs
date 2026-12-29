use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;

// Covers: Kiro lists a message it put into the turn among those it clears as
// the turn ends, and can tell of it before it answers the steer: it stays
// delivered, so it is not sent again as the next turn.
// Owner: Kiro session news.
#[test]
fn a_message_kiro_injected_stays_delivered_once_cleared() {
    let mut news = SessionNews::default();
    for kiro in [
        json!({"kind": "steering_injected", "messageId": "steer-1"}),
        json!({"kind": "steering_cleared", "messageIds": ["steer-1", "steer-2"]}),
    ] {
        let update = json!({"sessionUpdate": "session_info_update", "_meta": {"kiro": kiro}});
        news.hear(
            "session/update",
            &json!({"sessionId": "s", "update": update}),
        );
    }
    assert_eq!(
        ["steer-1", "steer-2", "steer-3"].map(|id| news.steer_fate(id)),
        [Some(Fate::Injected), Some(Fate::Dropped), None]
    );
}
