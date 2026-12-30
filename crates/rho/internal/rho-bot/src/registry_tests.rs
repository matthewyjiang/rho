use std::fs;

use futures_util::FutureExt as _;
use pretty_assertions::assert_eq;
use rho_protocol::{BotFace, SecretValue};
use rho_providers::credentials::CredentialStore as _;

use super::super::{
    test_support::{app, Fake, TOKEN},
    BotRegistry, Part, Refused,
};
use crate::paths::BotRoot;

// Covers: interrupted legacy cleanup forgotten, reused, or addressed as the next bot.
// Owner: registry persistence
#[tokio::test]
async fn pending_legacy_removal_is_adopted_once() {
    let fake = Fake::start().await;
    fs::write(
        fake.file(),
        r#"{"bot":null,"removal":{"whole":true,"token":true,"chat":"old","channels":{}}}"#,
    )
    .unwrap();
    let first = BotRegistry::new(fake.bots());
    let id = first.single().unwrap().id();
    drop(first);
    let registry = BotRegistry::new(fake.bots());
    let old = registry.get(id).unwrap();
    assert_eq!(old.root(), BotRoot::Legacy);
    assert_eq!(
        old.removal()
            .unwrap()
            .sessions()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["old"]
    );
    old.end_removal(Ok(())).unwrap();
    assert!(registry.all().is_empty());
    assert_eq!(
        old.add(&rho_protocol::BotAddParams::new("Pip", BotFace::Cat))
            .err(),
        Some(Refused::UnknownBot)
    );
    let new = registry
        .create(&rho_protocol::BotAddParams::new("Pip", BotFace::Cat).additional())
        .unwrap();
    assert!(new.id() != id);
    assert!(registry.get(id).is_err());
    assert!(registry.by_root(BotRoot::Legacy).is_err());
}

// Covers: a sign-in racing the first add and attaching to someone else's bot,
// or an older client following the last survivor.
// Owner: registry admission
#[tokio::test]
async fn discord_creation_requires_an_empty_machine() {
    let fake = Fake::start().await;
    let registry = BotRegistry::new(fake.bots());
    let bad = registry.create_discord(&SecretValue::new("bad")).await;
    assert_eq!(bad.err(), Some(Refused::BadToken));
    assert!(!fake.has_token() && !fake.file().exists());
    let token = SecretValue::new(TOKEN);
    let signing = registry.legacy().removing().await;
    let mut creating = Box::pin(registry.create_discord(&token));
    assert!(creating.as_mut().now_or_never().is_none());
    let add =
        || registry.create(&rho_protocol::BotAddParams::new("Pip", BotFace::Cat).additional());
    assert_eq!(add().err(), Some(Refused::Creating));
    drop(signing);
    let bot = creating.await.unwrap();
    let other = add().unwrap();
    fake.remove(&other, Part::Whole).await;
    assert!(registry.create_discord(&token).await.is_err());
    assert_eq!(registry.single().err(), Some(Refused::ChooseBot));
    fake.remove(&bot, Part::Whole).await;
    fake.world().profile["avatar"] = serde_json::Value::Null;
    let next = registry.create_discord(&token).await.unwrap();
    assert_eq!(fake.world().profile_changes.len(), 2);
    assert_ne!(bot.id(), next.id());
    assert_ne!(other.id(), next.id());
}

// Covers: duplicate Discord consumers, one bot deleting another's secret,
// or named removal leaving stale work and no aggregate change.
// Owner: registry and credential admission
#[tokio::test]
async fn applications_stay_reserved_until_their_own_cleanup_finishes() {
    let fake = Fake::start().await;
    let registry = BotRegistry::new(fake.bots());
    let add = || {
        registry
            .create(&rho_protocol::BotAddParams::new("Pip", BotFace::Cat).additional())
            .unwrap()
    };
    let (first, second) = (add(), add());
    let token = SecretValue::new(TOKEN);
    let (one, two) = tokio::join!(first.add_discord(&token), second.add_discord(&token));
    let (winner, other, refused) = if one.is_ok() {
        (&first, &second, two)
    } else {
        (&second, &first, one)
    };
    assert_eq!(refused.err(), Some(Refused::ApplicationInUse));
    let checks = fake
        .world()
        .asked
        .iter()
        .filter(|call| *call == "get /users/@me")
        .count();
    assert_eq!(checks, 1);
    assert_eq!(fake.world().profile_changes.len(), 1);
    let has = |key: &str| fake.credentials.get_secret(key).unwrap().is_some();
    assert!(has(&winner.token_key()) && !has(&other.token_key()));
    fake.world().app = app("10");
    other.add_discord(&token).await.unwrap();
    assert!(fake.has_token() && has(&second.token_key()));
    assert!(!fs::read_to_string(&second.0.identity.file)
        .unwrap()
        .contains(TOKEN));
    second.begin_removal(Part::Whole).await.unwrap();
    let registry = BotRegistry::new(fake.bots());
    let pending = registry.get(second.id()).unwrap();
    let mut changes = registry.subscribe();
    let third = registry
        .create(&rho_protocol::BotAddParams::new("Pip", BotFace::Cat).additional())
        .unwrap();
    assert!(changes.has_changed().unwrap());
    changes.borrow_and_update();
    third
        .set(&rho_protocol::BotSetParams::new(Some("Finch".into()), None))
        .unwrap();
    assert!(changes.has_changed().unwrap());
    fake.world().app = app(if winner.id() == second.id() {
        "9"
    } else {
        "10"
    });
    assert_eq!(
        third.add_discord(&token).await.err(),
        Some(Refused::ApplicationInUse)
    );
    pending
        .delete_token(&pending.removal().unwrap())
        .await
        .unwrap();
    changes.borrow_and_update();
    pending.end_removal(Ok(())).unwrap();
    assert!(changes.has_changed().unwrap());
    assert!(registry.all().iter().all(|bot| bot.id() != pending.id()));
    assert!(fake.has_token() && !has(&second.token_key()));
    assert_eq!(
        pending.add_discord(&token).await.err(),
        Some(Refused::UnknownBot)
    );
    third.add_discord(&token).await.unwrap();
}

// Covers: a copied or unreadable record silently demoting a multi-bot machine
// to a singleton, or a path alias selecting another bot.
// Owner: registry discovery
#[tokio::test]
async fn a_named_record_must_match_its_exact_address() {
    let fake = Fake::start().await;
    let registry = BotRegistry::new(fake.bots());
    let add = || {
        registry
            .create(&rho_protocol::BotAddParams::new("Pip", BotFace::Cat).additional())
            .unwrap()
    };
    let (legacy, named) = (add(), add());
    fs::copy(fake.file(), fake.file().with_file_name("bot-backup.json")).unwrap();
    let restored = BotRegistry::new(fake.bots());
    assert!(restored.get(legacy.id()).is_ok());
    assert!(restored.get(named.id()).is_ok());
    assert!(registry.by_root(BotRoot::Named(legacy.id())).is_err());
    assert!(super::super::canonical_id(&named.id().simple().to_string()).is_err());
    fs::copy(fake.file(), &named.0.identity.file).unwrap();
    let broken = BotRegistry::new(fake.bots());
    assert!(broken.all().is_empty());
    assert!(matches!(broken.single(), Err(Refused::Unreadable(_))));
}

// Covers: cleanup after restart deleting another bot's active conversation.
// Owner: registry discovery
#[tokio::test]
async fn conflicting_cleanup_keeps_the_whole_registry_offline() {
    let fake = Fake::start().await;
    let registry = BotRegistry::new(fake.bots());
    let add = || {
        registry
            .create(&rho_protocol::BotAddParams::new("Robin", BotFace::Cat).additional())
            .unwrap()
    };
    let (first, other) = (add(), add());
    let chat = rho_sdk::SessionId::new();
    first.set_chat(&chat).unwrap();
    other.set_chat(&chat).unwrap();
    other.begin_removal(Part::Whole).await.unwrap();
    let broken = BotRegistry::new(fake.bots());
    assert!(broken.all().is_empty());
    assert!(matches!(
        broken.get(first.id()),
        Err(Refused::Unreadable(_))
    ));
    let hidden = super::super::bot_sessions(fake.home(), first.root());
    assert!(hidden.contains(chat.as_str()));
}

// Covers: two approvals receiving the same session from a linked host
// before either approval's record has been saved.
// Owner: bot work admission
#[tokio::test]
async fn two_approvals_cannot_commit_the_same_linked_session() {
    use super::super::test_support::{CHANNEL, JOHN};
    let fake = Fake::start().await;
    let first = fake.in_channel().await;
    let registry = BotRegistry::new(first.clone());
    let second = registry
        .create(&rho_protocol::BotAddParams::new("Robin", BotFace::Cat).additional())
        .unwrap();
    fake.another_in_channel(&second).await;
    for bot in [&first, &second] {
        bot.set_level(CHANNEL, JOHN, rho_protocol::BotLevel::Work)
            .await
            .unwrap();
        fake.asks_for_work(bot, "A task");
    }
    let one = first.decide(&first.open_approvals()[0].0).unwrap();
    let two = second.decide(&second.open_approvals()[0].0).unwrap();
    let session = "same-session";
    let competing = || registry.start_work(session, || two.started(session));
    let started = registry.start_work(session, || {
        assert_eq!(competing(), Err(Refused::OtherWork));
        one.started(session)
    });
    assert_eq!(started, Ok(true));
    assert_eq!(competing(), Err(Refused::OtherWork));
    assert!(first.has_work_of(session) && !second.has_work_of(session));
    let replacement = "reopened";
    registry
        .start_work(replacement, || {
            let overlap = registry.start_work(replacement, || two.started(replacement));
            assert_eq!(overlap, Err(Refused::OtherWork));
            first.work_moved(session, replacement)
        })
        .unwrap();
    let gone = rho_sdk::SessionId::new();
    first.set_chat(&gone).unwrap();
    first.begin_removal(Part::Whole).await.unwrap();
    let collision = registry.start_work(gone.as_str(), || two.started(gone.as_str()));
    assert_eq!(collision, Err(Refused::OtherWork));
}

// Covers: adoption silently replacing a working legacy chat, its Discord
// access and pending questions, or its memory with those of a new bot.
// Owner: registry persistence
#[tokio::test]
async fn legacy_record_keeps_its_conversations_and_access_in_place() {
    use super::super::{
        memory::FILE,
        test_support::{CHANNEL, JOHN},
    };
    let fake = Fake::start().await;
    let old = fake.in_channel().await;
    let shared = tempfile::tempdir().unwrap();
    old.set_can_read(CHANNEL, shared.path(), /*allowed*/ true)
        .unwrap();
    old.set_level(CHANNEL, JOHN, rho_protocol::BotLevel::Work)
        .await
        .unwrap();
    old.set_chat(&rho_sdk::SessionId::new()).unwrap();
    old.set_session(CHANNEL, "legacy-channel").unwrap();
    fake.asks_for_work(&old, "Legacy request");
    let folder = old.chat_folder();
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(FILE), "old memory").unwrap();
    let before = old.state().record.clone();
    fs::write(fake.file(), serde_json::to_vec(&before).unwrap()).unwrap();
    drop(old);
    let registry = BotRegistry::new(fake.bots());
    let id = registry.single().unwrap().id();
    let other = registry
        .create(&rho_protocol::BotAddParams::new("Robin", BotFace::Cat).additional())
        .unwrap();
    assert!(!other.chat_folder().join(FILE).exists());
    assert!(other.open_approvals().is_empty());
    drop(registry);
    let restarted = BotRegistry::new(fake.bots());
    let same = restarted.get(id).unwrap();
    assert_eq!(&same.state().record, &before);
    assert_eq!(same.chat_folder(), folder);
    assert_eq!(fs::read_to_string(folder.join(FILE)).unwrap(), "old memory");
    assert_eq!(same.open_approvals().len(), 1);
    assert!(fake.has_token());
    assert!(same.api().await.is_ok());
}

// Covers: losing the legacy record also making an old channel conversation
// impossible to open or giving it the rights of an ordinary session.
// Owner: bot workspace resolution
#[tokio::test]
async fn an_orphaned_legacy_conversation_is_still_a_channel() {
    use super::super::test_support::CHANNEL;
    let fake = Fake::start().await;
    let original = fake.in_channel().await;
    let talk = rho_sdk::SessionId::new();
    original.set_session(CHANNEL, talk.as_str()).unwrap();
    fs::remove_file(fake.file()).unwrap();
    let registry = BotRegistry::new(fake.bots());
    let owner = registry.by_root(BotRoot::Legacy).unwrap();
    let seat = owner.session_in(CHANNEL.into(), &talk);
    assert!(seat.channel().is_some() && !seat.is_current());
    assert!(registry.get(owner.id()).is_err());
}
