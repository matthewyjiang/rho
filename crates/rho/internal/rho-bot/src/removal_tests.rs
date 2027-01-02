use std::path::Path;

use futures_util::FutureExt;
use pretty_assertions::assert_eq;
use rho_protocol::{BotFace, BotRemoval, SecretValue};
use rho_sdk::SessionId;

use super::{
    super::{
        service::bot_sessions,
        test_support::{Fake, CHANNEL, OTHER, TOKEN as SECRET},
    },
    *,
};

/// A bot with a private chat and a channel where a second session answers.
async fn talking(fake: &Fake) -> Bots {
    let bots = fake.in_channel().await;
    let chat = SessionId::from_string("chat").unwrap();
    bots.set_chat(&chat).unwrap();
    bots.set_session(CHANNEL, "first").unwrap();
    bots.set_session(CHANNEL, "second").unwrap();
    bots
}

fn write(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "text").unwrap();
}

// Covers: a conversation, an earlier one or a token forgotten when what it
// belongs to is removed, also over a restart; one that belongs to another part
// deleted; something added meanwhile that the removal would take along; a
// conversation listed while it is being deleted
// Owner: runtime contract
#[tokio::test]
async fn a_removal_names_all_of_its_part_until_it_is_deleted() {
    for (part, sessions, token) in [
        (Part::Channel(CHANNEL), vec!["first", "second"], false),
        (Part::Discord, vec!["first", "second"], true),
        (Part::Whole, vec!["chat", "first", "second"], true),
    ] {
        let named = |ids: &[&str]| {
            ids.iter()
                .map(|id| (*id).to_owned())
                .collect::<BTreeSet<_>>()
        };
        let fake = Fake::start().await;
        let bots = talking(&fake).await;
        bots.begin_removal(part).await.unwrap();
        let bots = [bots, fake.bots()];
        for bots in &bots {
            let removal = bots.removal().unwrap();
            assert_eq!(
                removal.sessions().cloned().collect::<BTreeSet<_>>(),
                named(&sessions)
            );
            assert_eq!((removal.whole, removal.token), (part == Part::Whole, token));
        }
        let [_, bots] = bots;
        let hidden = bot_sessions(fake.home(), crate::paths::BotRoot::Legacy);
        assert_eq!(hidden, named(&["chat", "first", "second"]));

        let failed = bots.end_removal(Err("it is held".to_owned()));
        assert_eq!(failed, Err(Refused::NotRemoved("it is held".to_owned())));
        assert_eq!(bots.shown().removal_waits.as_deref(), Some("it is held"));
        let refused = Refused::Removing("it is held".to_owned());
        let signed_in = bots.add_discord(&SecretValue::new(SECRET)).await;
        assert_eq!(signed_in.err(), Some(refused.clone()));
        match part {
            Part::Whole => {
                assert_eq!(
                    bots.add(&rho_protocol::BotAddParams::new(
                        "Pip",
                        rho_protocol::BotFace::default()
                    ))
                    .err(),
                    Some(refused)
                );
            }
            Part::Discord => assert_eq!(bots.chat(), Ok(Some("chat".to_owned()))),
            Part::Channel(channel) => {
                assert_eq!(bots.add_channel(channel).await.err(), Some(refused));
            }
        }

        bots.end_removal(Ok(())).unwrap();
        assert_eq!(fake.bots().removal(), None);
        assert_eq!(bots.shown().removal_waits, None);
        let bots = fake.bot();
        bots.add_discord(&SecretValue::new(SECRET)).await.unwrap();
    }
}

// Covers: two parts removed one after the other, of which only the last is
// deleted
// Owner: runtime contract
#[tokio::test]
async fn a_second_removal_joins_the_first() {
    let fake = Fake::start().await;
    let bots = talking(&fake).await;
    bots.begin_removal(Part::Channel(CHANNEL)).await.unwrap();
    bots.begin_removal(Part::Whole).await.unwrap();
    let removal = bots.removal().unwrap();
    assert_eq!(removal.sessions().count(), 3);
    assert!(removal.whole && removal.token);
    bots.end_removal(Ok(())).unwrap();
    assert_eq!((bots.shown().bot, bots.shown().removal_waits), (None, None));
}

// Covers: a sign-in or a second removal that waits without a word for a
// deletion, which waits for someone to unlock the credential store
// Owner: runtime contract
#[tokio::test]
async fn nothing_waits_for_a_deletion_that_waits() {
    let fake = Fake::start().await;
    let bots = talking(&fake).await;
    bots.begin_removal(Part::Discord).await.unwrap();
    let _removing = bots.removing().await;
    bots.removal_waits("it is locked");
    let token = SecretValue::new(SECRET);
    let signed_in = bots.add_discord(&token).now_or_never();
    let removed = bots.begin_removal(Part::Whole).now_or_never();
    let refused = Refused::Removing("it is locked".to_owned());
    assert_eq!(
        (signed_in.map(Result::err), removed.map(Result::err)),
        (Some(Some(refused.clone())), Some(Some(refused)))
    );
}

// Covers: another channel's files, the memory or what a link leads to deleted
// with a channel, or a question that doesn't name what would go
// Owner: runtime contract
#[tokio::test]
async fn only_the_files_of_the_part_go() {
    let fake = Fake::start().await;
    let bots = talking(&fake).await;
    let (channel, other) = (bots.folder(CHANNEL), bots.folder(OTHER));
    let memory = bots.chat_folder().join(memory::FILE);
    let log = bots.chat_folder().join(memory::LOG);
    let outside = fake.home().join("outside/kept.txt");
    let files = [
        channel.join("a.txt"),
        channel.join("deep/b.txt"),
        other.join("c.txt"),
    ];
    for file in files.iter().chain([&memory, &log, &outside]) {
        write(file);
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.parent().unwrap(), channel.join("link")).unwrap();

    let deep = Path::new("deep").join("b.txt").display().to_string();
    let mut named = vec!["a.txt".to_owned(), deep];
    named.extend(cfg!(unix).then(|| "link".to_owned()));
    let count = named.len() as u64;
    let would = bots.would_remove(Part::Channel(CHANNEL)).await.unwrap();
    let of_channel = BotRemoval::new(
        /*chat*/ false, /*channel_conversations*/ 2, /*memory*/ false,
        /*token*/ false, named, count,
    );
    assert_eq!(would, of_channel);
    let would = bots.would_remove(Part::Whole).await.unwrap();
    assert_eq!((would.chat, would.memory, would.token), (true, true, true));
    assert_eq!(
        (would.channel_conversations, would.file_count),
        (2, count + 1)
    );
    assert_eq!(bots.removal(), None);

    bots.begin_removal(Part::Channel(CHANNEL)).await.unwrap();
    bots.delete_folders(&bots.removal().unwrap()).await.unwrap();
    assert!(!channel.exists());
    assert!(files[2].exists() && memory.exists() && log.exists() && outside.exists());

    bots.begin_removal(Part::Whole).await.unwrap();
    let removal = bots.removal().unwrap();
    bots.delete_folders(&removal).await.unwrap();
    assert!(!bots.chat_folder().exists());
    assert!(outside.exists());
    // As after a crash just before the note went.
    bots.delete_folders(&removal).await.unwrap();
}

// Covers: files elsewhere deleted because a folder of the bot was replaced with
// a link to theirs; or half of the bot gone before that is found
// Owner: runtime contract
#[cfg(unix)]
#[tokio::test]
async fn nothing_is_deleted_through_a_link() {
    for part in [Part::Channel(CHANNEL), Part::Whole] {
        // The channel's folder, or the one it is in.
        for is_channel in [true, false] {
            let fake = Fake::start().await;
            let bots = talking(&fake).await;
            let elsewhere = fake.home().join("elsewhere");
            let kept = elsewhere.join(CHANNEL.to_string()).join("kept.txt");
            write(&kept);
            let (link, to) = match is_channel {
                true => (bots.folder(CHANNEL), kept.parent().unwrap()),
                false => (bots.chat_folder(), elsewhere.as_path()),
            };
            fs::remove_dir_all(&link).unwrap();
            std::os::unix::fs::symlink(to, &link).unwrap();
            // The link itself goes with the folder it is in.
            let link_goes = part == Part::Whole && is_channel;
            let would = bots.would_remove(part).await;
            assert_eq!(would.is_ok(), link_goes, "{would:?}");
            let before = bots.shown();
            let began = bots.begin_removal(part).await;
            assert_eq!(began.is_ok(), link_goes, "{began:?}");
            if !link_goes {
                assert_eq!(bots.shown(), before);
                // One that comes after the removal began.
                fs::remove_file(&link).unwrap();
                bots.begin_removal(part).await.unwrap();
                std::os::unix::fs::symlink(to, &link).unwrap();
            }
            let deleted = bots.delete_folders(&bots.removal().unwrap()).await;
            assert_eq!(deleted.is_ok(), link_goes, "{deleted:?}");
            assert!(kept.exists());
        }
    }
}

// Covers: who asked the bot for what kept after it was deleted, as Rho was once
// killed while it wrote that; a file another part of Rho is just writing
// deleted with it
// Owner: runtime contract
#[tokio::test]
async fn what_a_kill_left_of_writing_the_record_goes_with_the_bot() {
    let fake = Fake::start().await;
    let bots = talking(&fake).await;
    let folder = fake.file().parent().unwrap().to_owned();
    fs::copy(fake.file(), folder.join("bot.json.tmp")).unwrap();
    write(&folder.join(".tmpOther1"));
    fake.remove(&bots, Part::Whole).await;
    let left = fs::read_dir(&folder).unwrap();
    let left: BTreeSet<_> = left.map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(left, [".tmpOther1", "bot.json"].map(Into::into).into());
    assert!(!fs::read_to_string(fake.file()).unwrap().contains("first"));
}
