use pretty_assertions::assert_eq;

use super::*;

const JOHN: AccountId = AccountId(3);

fn post(text: &str, mention: &[AccountId]) -> Post {
    Post::new(text, mention.to_vec(), "nonce".to_owned())
}

// Covers: an answer Discord refuses for its length, or that loses its end or
// its code block
// Owner: pure unit
#[test]
fn a_long_answer_is_its_beginning_with_the_whole_in_a_file() {
    let long = format!(
        "Here:\n```rust\n{}```\nThat's it.",
        "let 🦀 = 1;\n".repeat(300)
    );
    let short = post(&long, &[JOHN]);
    assert_eq!(short.whole.as_deref(), Some(&*long));
    assert!(units(&short.text) <= LONGEST);
    assert!(short.text.starts_with("<@3> Here:\n```rust\nlet"));
    assert!(
        short.text.ends_with("let 🦀 = 1;\n```\n…"),
        "{}",
        short.text
    );

    let fits = "é".repeat(LONGEST);
    assert_eq!(post(&fits, &[]).text, fits);
    let one_line = post(&(fits + "é"), &[]);
    assert!(units(&one_line.text) <= LONGEST && one_line.whole.is_some());
}

// Covers: text that @s everyone, a role or an account nobody chose
// Owner: pure unit
#[test]
fn a_message_pings_only_whom_it_names() {
    let text = "@everyone @here <@&9> <@8> <@3> look";
    let place = Place {
        channel: ChannelId(100),
        reply_to: Some(MessageId(201)),
    };
    let body = post(text, &[JOHN, AccountId(4)]).body(place);
    assert_eq!(
        body,
        json!({
            "content": "<@3> <@4> @everyone @here <＠&9> <＠8> <＠3> look",
            "allowed_mentions": { "parse": [], "users": ["3", "4"], "replied_user": false },
            "nonce": "nonce",
            "enforce_nonce": true,
            "message_reference": { "message_id": "201", "fail_if_not_exists": false },
        })
    );
}
