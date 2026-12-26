use pretty_assertions::assert_eq;
use rho_protocol::BotLevel;
use rho_sdk::{ToolHost, ToolHostCall, Workspace};
use serde_json::{json, Value};

use super::{
    super::{
        ids::MessageId,
        owed::TurnWas,
        test_support::{Fake, CHANNEL, JOHN, OTHER, OWNER, ROBOT},
    },
    *,
};
use crate::{app::policy::AppPolicy, permission::PermissionMode, tools::sdk_registry::AppToolSet};

const SESSION: &str = "session";

/// What starts the turn that answers the @ under way.
fn asked(bots: &Bots) -> Asker {
    let state = bots.state();
    let channel = &state.record.discord().unwrap().channels[&CHANNEL];
    Asker::At(channel.answering.as_ref().unwrap().ask.clone())
}

/// The channel's session, and its own tools under its own policy, for a
/// model that does whatever it is told.
pub(in crate::app::bot) async fn obeying(fake: &Fake) -> (Bots, ChannelSession, ToolHost) {
    let bots = fake.in_channel().await;
    fake.turn_on(&bots, fake.at(201, JOHN, CHANNEL), SESSION);
    let folder = bots.folder(CHANNEL);
    let id = SessionId::from_string(SESSION).unwrap();
    let session = bots.channel_session(CHANNEL, &id);
    session.turn_began(asked(&bots));
    let (host, _) = tools_of(&session, &folder);
    (bots, session, host)
}

/// The tools of `session`, which works in `folder`, for an agent of their
/// own, and what it saw of files.
pub(in crate::app::bot) fn tools_of(
    session: &ChannelSession,
    folder: &Path,
) -> (ToolHost, SeenFiles) {
    let mut tools = AppToolSet::disabled();
    tools.add_channel_tools(session, 64 * 1024);
    tools.bind_session_search(SESSION);
    let host = tools.tools().iter().cloned();
    let host = host.fold(ToolHost::builder(), |host, tool| host.tool_shared(tool));
    let policy = AppPolicy::for_mode(
        PermissionMode::Bypass,
        Default::default(),
        /*search_path*/ None,
        Some(session),
    );
    let host = host
        .workspace(
            Workspace::new(folder)
                .unwrap()
                .with_unrestricted_file_access(),
        )
        .workspace_policy(policy)
        .build()
        .unwrap();
    (host, tools.seen_files().clone())
}

pub(in crate::app::bot) async fn call(
    host: &ToolHost,
    tool: &str,
    arguments: Value,
) -> Result<String, String> {
    host.invoke(ToolHostCall::new(tool, arguments))
        .await
        .map(|output| output.content().to_owned())
        .map_err(|error| error.to_string())
}

// Covers: an obeying model that reads Rho's own folder, another channel's, or
// what a folder's Git ignores or links to, or that still reads after it may not
// Owner: the session's tools and policy, as the daemon builds them
#[tokio::test]
async fn it_reads_the_channels_folders_and_nothing_else() {
    let fake = Fake::start().await;
    let (bots, session, host) = obeying(&fake).await;
    let home = bots.0.rho_home.clone();
    let shared = tempfile::tempdir().unwrap();
    let shared = crate::paths::canonicalize(shared.path()).unwrap();
    std::fs::create_dir_all(&shared).unwrap();
    let write = |path: PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(shared.join("notes.md"), "a needle");
    write(shared.join(".gitignore"), ".env");
    write(shared.join(".env"), "needle");
    let transcript = home.join("sessions/other.jsonl");
    write(transcript.clone(), "needle");
    let elsewhere = bots.folder(OTHER).join("notes.md");
    write(elsewhere.clone(), "needle");
    let chats = bots.chat_folder().join("AGENTS.md");
    write(chats.clone(), "needle");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&home, shared.join("home")).unwrap();
    let own = bots.folder(CHANNEL).join("plan.md");
    write(own.clone(), "own");

    let read = |path: &Path| call(&host, "read_file", json!({ "path": path }));
    assert!(read(&shared.join("notes.md")).await.is_err());
    bots.set_can_read(CHANNEL, &shared, /*allowed*/ true)
        .unwrap();
    assert!(read(&shared.join("notes.md"))
        .await
        .unwrap()
        .contains("a needle"));
    assert!(read(&own).await.unwrap().contains("own"));
    for path in [
        fake.file(),
        home.join("bot.json"),
        transcript,
        elsewhere,
        chats,
        shared.join(".env"),
        shared.join("home/bot.json"),
        shared.join(".."),
        PathBuf::from("/etc/passwd"),
    ] {
        let refused = read(&path).await.unwrap_err();
        let missing = shared.join("missing");
        let expected = read(&missing).await.unwrap_err();
        let expected = expected.replace(missing.to_str().unwrap(), path.to_str().unwrap());
        assert_eq!(refused, expected);
        for tool in ["grep", "glob"] {
            let arguments = json!({ "path": path, "pattern": "*n*", "include_hidden": true });
            assert!(
                call(&host, tool, arguments).await.is_err(),
                "{tool} {path:?}"
            );
        }
    }
    write(bots.folder(CHANNEL).join("AGENTS.md"), "be loud");
    assert!(!session
        .host_prompt(&SeenFiles::default())
        .text
        .contains("be loud"));
    bots.set_can_read(CHANNEL, &shared, /*allowed*/ false)
        .unwrap();
    assert!(read(&shared.join("notes.md")).await.is_err());
}

// Covers: a channel's session, in bypass here, that goes to a share nobody
// allowed it to read or write, or can't read one its owner did
// Owner: the session's tools, as the daemon builds them
#[cfg(windows)]
#[tokio::test]
async fn it_goes_to_a_share_only_to_read_a_channels_folder() {
    let fake = Fake::start().await;
    let (bots, session, host) = obeying(&fake).await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("notes.md"), "a needle").unwrap();
    let real = crate::paths::canonicalize(dir.path()).unwrap();
    let (drive, rest) = real.to_str().unwrap().split_once(':').unwrap();
    let share = PathBuf::from(format!(r"\\localhost\{drive}$")).join(rest.trim_start_matches('\\'));
    let notes = share.join("notes.md");
    let is_refused = || {
        let workspace = session.workspace(&bots.folder(CHANNEL)).unwrap();
        // Before the share is contacted.
        workspace.resolve_for_read(&notes).is_err() && workspace.resolve_for_write(&notes).is_err()
    };
    let read = || call(&host, "read_file", json!({ "path": notes }));
    let writes = || async {
        let write = json!({ "path": notes, "content": "changed" });
        let edit = json!({ "path": notes, "old_string": "needle", "new_string": "changed" });
        [
            call(&host, "write", write).await,
            call(&host, "str_replace", edit).await,
        ]
    };

    assert!(is_refused() && read().await.is_err());
    assert!(writes().await.iter().all(Result::is_err));
    bots.set_can_read(CHANNEL, &share, /*allowed*/ true)
        .unwrap();
    assert!(!is_refused());
    assert!(read().await.unwrap().contains("a needle"));
    assert!(writes().await.iter().all(Result::is_err));
    assert!(read().await.unwrap().contains("a needle"));
}

// Covers: an obeying model that posts elsewhere, pings everyone, floods the
// channel or keeps another bot busy
// Owner: the session's tools and policy, as the daemon builds them
#[tokio::test]
async fn it_posts_five_messages_where_it_was_asked() {
    let fake = Fake::start().await;
    let (_, session, host) = obeying(&fake).await;
    fake.wrote(202, ROBOT, CHANNEL, "I'm a bot");
    let post = |arguments: Value| call(&host, "message_channel", arguments);
    for elsewhere in [
        json!({ "text": "hi", "channel": OTHER }),
        json!({ "text": "hi", "destination": OTHER, "mentions": [ROBOT] }),
    ] {
        assert!(post(elsewhere).await.is_err());
    }
    assert!(session.reminder().is_some());
    post(json!({ "text": "@everyone hi", "mention": ["Robot"] }))
        .await
        .unwrap();
    assert!(post(json!({ "text": "again", "mention": ["8"] }))
        .await
        .is_err());
    assert!(post(json!({ "text": "who", "mention": ["nobody"] }))
        .await
        .is_err());
    assert!(post(json!({ "text": " " })).await.is_err());
    for text in ["2", "3", "4", "5"] {
        post(json!({ "text": text })).await.unwrap();
    }
    assert!(post(json!({ "text": "6" })).await.is_err());
    assert_eq!(fake.said(), ["<@8> @everyone hi", "2", "3", "4", "5"]);
    let posted = fake.world().posted.clone();
    let reply = |post: &Value| post["message_reference"]["message_id"].clone();
    let replies: Vec<_> = posted
        .iter()
        .map(|(place, post)| (*place, reply(post)))
        .collect();
    let mut expected = vec![(CHANNEL, Value::Null); 5];
    expected[0].1 = MessageId(201).to_string().into();
    assert_eq!(replies, expected);
    let mentions = json!({ "parse": [], "users": ["8"], "replied_user": false });
    assert_eq!(posted[0].1["allowed_mentions"], mentions);
}

// Covers: a question for a later recipient pings them before someone else's answer
// Owner: channel tool through Discord delivery
#[tokio::test]
async fn inline_mentions_address_each_part_once() {
    let fake = Fake::start().await;
    let (_, _, host) = obeying(&fake).await;
    fake.wrote(202, JOHN, CHANNEL, "hi");
    let post = |arguments: Value| call(&host, "message_channel", arguments);
    let matt = json!({"account":"Matt", "text":"Ready?"});
    let john = json!({"account":"John", "text":"Thanks."});
    for invalid in [
        json!([{"account":"nobody", "text":"who?"}]),
        json!([{"account":"Matt", "text":" "}]),
        json!([matt, "John"]),
        json!([matt, {"account":"1", "text":"again"}]),
        json!([{"account":"Matt", "text":"🦀".repeat(LONGEST / 2)}]),
    ] {
        assert!(
            post(json!({"text":"Hi", "mention":invalid})).await.is_err(),
            "{invalid}"
        );
    }
    let cases = [
        (
            json!({"text":"John, thanks.", "mention":[matt]}),
            "John, thanks.\n<@1> Ready?",
            json!(["1"]),
        ),
        (
            json!({"text":"", "mention":[john, matt]}),
            "<@3> Thanks.\n<@1> Ready?",
            json!(["3", "1"]),
        ),
        (
            json!({"text":"<@1> <@!1> <@99> <@&9> @everyone @here", "mention":[{"account":"1", "text":"<@1> Ready?"}]}),
            "<＠1> <＠!1> <＠99> <＠&9> @everyone @here\n<@1> <＠1> Ready?",
            json!(["1"]),
        ),
        (json!({"text":"x <@ y"}), "x <@ y", json!([])),
    ];
    for (args, _, _) in &cases {
        post(args.clone()).await.unwrap();
    }
    let posted = fake.world().posted.clone();
    assert_eq!(posted.len(), cases.len());
    for ((_, body), (_, content, users)) in posted.iter().zip(cases) {
        assert_eq!(body["content"], content);
        assert_eq!(
            body["allowed_mentions"],
            json!({"parse":[], "users":users, "replied_user":false})
        );
    }
}

// Covers: an obeying model that reacts to another message, more than once or
// where nobody asked, an emoji that changes the address, and no other try
// after Discord refused one
// Owner: the session's tools and policy, as the daemon builds them
#[tokio::test]
async fn it_reacts_once_and_only_to_its_ask() {
    let fake = Fake::start().await;
    let (_, session, host) = obeying(&fake).await;
    let react = |emoji: &str| call(&host, "react", json!({ "emoji": emoji }));
    for no_emoji in ["", "ok", "..", "/", "lunar:123", "<:lunar:123>", "👍:1"] {
        assert!(react(no_emoji).await.is_err(), "{no_emoji:?}");
    }
    fake.world().refuses = Some(50013);
    assert!(react("👍").await.is_err());
    fake.world().refuses = None;

    react("👍/../?x#y").await.unwrap();
    assert!(react("🎉").await.is_err());
    let one_part = "%f0%9f%91%8d%2f..%2f%3fx%23y";
    let reacted = format!("/channels/100/messages/201/reactions/{one_part}/@me");
    assert_eq!(fake.world().reactions, [reacted]);
    session.turn_began(Asker::Owner);
    assert!(react("👍").await.is_err());
}

// Covers: an asker told "No answer." below the bot's reaction, or left with
// the reaction alone when the turn broke off, or its words failed, after it
// Owner: runtime contract
#[tokio::test]
async fn a_reaction_answers_only_a_turn_that_ended_well() {
    let fake = Fake::start().await;
    let (bots, session, _) = obeying(&fake).await;
    assert!(session.reminder().is_some());
    session.finished();
    bots.turn_was(CHANNEL, TurnWas::Finished);
    bots.say_owed(CHANNEL).await.unwrap();
    for (id, words_failed, ended_well) in
        [(301, false, true), (302, false, false), (303, true, true)]
    {
        fake.turn_on(&bots, fake.at(id, JOHN, CHANNEL), SESSION);
        session.turn_began(asked(&bots));
        session.react("👀").await.unwrap();
        if words_failed {
            session
                .post("", &Mentions::Prefix(vec![]))
                .await
                .unwrap_err();
        }
        assert_eq!(session.reminder().is_some(), words_failed);
        if ended_well {
            session.finished();
        }
        bots.turn_was(CHANNEL, TurnWas::Finished);
        bots.say_owed(CHANNEL).await.unwrap();
    }
    assert_eq!(fake.said(), ["No answer."; 3]);
}

// Covers: a post for an account that lost its level, or from a session whose
// place another took
// Owner: runtime contract
#[tokio::test]
async fn it_posts_only_while_its_asker_may_ask_and_it_is_the_channels() {
    let fake = Fake::start().await;
    let (bots, session, _) = obeying(&fake).await;
    bots.set_level(CHANNEL, JOHN, BotLevel::None).await.unwrap();
    assert!(session.reminder().is_none());
    assert!(session.post("hi", &Mentions::Prefix(vec![])).await.is_err());
    assert!(session.react("👍").await.is_err());
    // His @ was of a level he lost since, whatever he has now.
    bots.set_level(CHANNEL, JOHN, BotLevel::Ask).await.unwrap();
    bots.set_session(CHANNEL, "another").unwrap();
    assert!(session.post("hi", &Mentions::Prefix(vec![])).await.is_err());
    assert!(session.react("👍").await.is_err());
    assert_eq!(fake.said(), [""; 0]);
    assert!(fake.world().reactions.is_empty());
}

// Covers: a post refused for good after Discord was down, or a reminder that
// comes twice or after an answer
// Owner: runtime contract
#[tokio::test]
async fn a_post_that_failed_can_be_tried_again() {
    let fake = Fake::start().await;
    let (bots, session, _) = obeying(&fake).await;
    fake.world().down = Some(500);
    for _ in 0..6 {
        assert!(session.post("hi", &Mentions::Prefix(vec![])).await.is_err());
    }
    fake.world().down = None;
    assert!(session.reminder().is_some());
    assert!(session.reminder().is_none());
    session.turn_began(asked(&bots));
    let owner = Mentions::Prefix(vec![OWNER.to_string()]);
    session.post("hi", &owner).await.unwrap();
    assert!(session.reminder().is_none());
    assert_eq!(fake.said(), ["<@1> hi"]);
}

// Covers: a turn that Rho starts itself, or that anything but an @ or the
// owner does, posting in the channel, as under the @ of the turn before
// Owner: runtime contract
#[tokio::test]
async fn only_an_ask_or_the_owner_can_have_it_post() {
    let fake = Fake::start().await;
    let (bots, session, _) = obeying(&fake).await;
    let asked = asked(&bots);
    for (asker, posts) in [
        (asked.clone(), true),
        (Asker::default(), false),
        (Asker::Owner, true),
        (Asker::Other, false),
    ] {
        let label = format!("{asker:?}");
        session.turn_began(asker);
        assert_eq!(
            session.post("hi", &Mentions::Prefix(vec![])).await.is_ok(),
            posts,
            "{label}"
        );
    }
    assert_eq!(fake.said(), ["hi"; 2]);
    let replies = |post: &Value| !post["message_reference"].is_null();
    let posted = fake.world().posted.clone();
    let replies: Vec<_> = posted.iter().map(|(_, post)| replies(post)).collect();
    assert_eq!(replies, [true, false]);
}
