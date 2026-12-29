use serde_json::{json, Value};

use super::{addresses, AccountId, RoleId};

const ME: AccountId = AccountId(2);

// Covers: the bot answering what is no @ of it, or staying silent at one
// Owner: pure unit
#[test]
fn only_a_typed_and_delivered_at_counts() {
    let me = json!([{ "id": "2", "username": "me" }]);
    let none = json!([]);
    let person = json!({ "author": { "id": "1", "username": "john" } });
    let bot = json!({ "author": { "id": "3", "username": "john-rho", "bot": true } });
    let itself = json!({ "author": { "id": "2", "username": "me", "bot": true } });
    let webhook = json!({ "author": { "id": "1", "username": "john" }, "webhook_id": "9" });
    let rows: [(&str, &str, &Value, u8, &Value, bool); 15] = [
        ("typed", "<@2> hi", &me, 0, &person, true),
        ("typed in the older form", "<@!2> hi", &me, 0, &person, true),
        ("typed in a reply", "<@2> hi", &me, 19, &person, true),
        ("typed by a bot", "<@2> hi", &me, 0, &bot, true),
        ("a reply's ping", "thanks", &me, 19, &person, false),
        ("a bot not allowed to @", "<@2> hi", &none, 0, &bot, false),
        ("the bot's role", "<@&5> hi", &none, 0, &person, true),
        ("the bot's role by a bot", "<@&5> hi", &none, 0, &bot, false),
        ("another role", "<@&6> hi", &none, 0, &person, false),
        ("everyone", "@everyone hi", &none, 0, &person, false),
        (
            "someone else",
            "<@22> hi",
            &json!([{ "id": "22", "username": "sam" }]),
            0,
            &person,
            false,
        ),
        ("a pin's notice", "<@2>", &me, 6, &person, false),
        ("a webhook", "<@2> hi", &me, 0, &webhook, false),
        ("itself", "<@2> hi", &me, 0, &itself, false),
        ("no text", "", &me, 0, &person, false),
    ];
    for (what, content, mentions, kind, from, counts) in rows {
        let mut message =
            json!({ "id": "7", "content": content, "mentions": mentions, "type": kind });
        let from = from.as_object().unwrap().clone();
        message.as_object_mut().unwrap().extend(from);
        let message = serde_json::from_value(message).unwrap();
        assert_eq!(addresses(&message, ME, Some(RoleId(5))), counts, "{what}");
    }
}
