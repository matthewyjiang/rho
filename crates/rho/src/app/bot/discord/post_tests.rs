use pretty_assertions::assert_eq;

use super::*;

const JOHN: AccountId = AccountId(3);

// Covers: an answer Discord refuses for its length, or that loses its end or
// its code block
// Owner: pure unit
#[test]
fn a_long_answer_is_its_beginning_with_the_whole_in_a_file() {
    let long = format!(
        "@John Here:\n```rust\n{}```\nThat's it.",
        "let 🦀 = 1;\n".repeat(300)
    );
    let short = Post::reply(&long, vec![("John", JOHN)]).unwrap();
    assert_eq!(short.whole.as_deref(), Some(&*long));
    assert!(units(&short.text) <= LONGEST);
    assert!(short.text.starts_with("<@3> Here:\n```rust\nlet"));
    assert!(
        short.text.ends_with("let 🦀 = 1;\n```\n…"),
        "{}",
        short.text
    );

    let fits = "é".repeat(LONGEST);
    assert_eq!(Post::reply(&fits, Vec::new()).unwrap().text, fits);
    let one_line = Post::reply(&(fits + "é"), Vec::new()).unwrap();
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
    let post = Post::reply(text, vec![("Jane", AccountId(4)), ("John", JOHN)]).unwrap();
    let body = post.body(place);
    assert_eq!(
        body,
        json!({
            "content": format!("<@4> {text}"),
            "allowed_mentions": { "parse": [], "users": ["3", "4"], "replied_user": false },
            "nonce": post.nonce,
            "enforce_nonce": true,
            "message_reference": { "message_id": "201", "fail_if_not_exists": false },
        })
    );
}

// Covers: approving a one-shot message that only fits without its mentions.
// Owner: Discord post formatting
#[test]
fn one_shot_posts_must_fit_with_their_mentions() {
    let text = format!("{}!", "🦀".repeat(997));
    let members = ["3".to_owned()];
    let fits = Post::once(&text, &members).unwrap();
    assert_eq!(fits.text, format!("<@3> {text}"));
    assert_eq!(fits.whole, None);
    assert!(Post::once(&(text + "!"), &members).is_err());
}
