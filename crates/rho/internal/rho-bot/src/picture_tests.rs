use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use pretty_assertions::assert_eq;
use rho_protocol::{BotAddParams, BotFace, BotId, BotPicture, BotSetParams, SecretValue};
use serde_json::json;
use tokio::{sync::oneshot, time::timeout};

use crate::{
    test_support::{png, Fake, TOKEN, TRIPWIRE},
    Bots, Part, Refused,
};

// Distinct valid PNGs, neither the fallback for this look nor the default face.
const FIRST: &[u8] = include_bytes!("faces/cloud.png");
const NEXT: &[u8] = include_bytes!("faces/sprout.png");

fn update(bytes: &[u8]) -> BotSetParams {
    let mut params = BotSetParams::new(BotId::new("any"), None, None);
    params.look = Some(
        serde_json::from_value(json!({
            "shape":"cat", "material":"metal", "body":"#123456", "eyes":"#ffffff", "depth":6
        }))
        .unwrap(),
    );
    params.picture = Some(BotPicture::new(bytes.to_vec()).unwrap());
    params.on_discord = true;
    params
}

fn uploaded(fake: &Fake, expected: &[&[u8]]) {
    let world = fake.world();
    assert_eq!(world.profile_changes.len(), expected.len());
    for (change, bytes) in world.profile_changes.iter().zip(expected) {
        let url = format!("data:image/png;base64,{}", STANDARD.encode(bytes));
        assert!(change["avatar"] == url, "wrong picture on Discord");
    }
}

fn kept(fake: &Fake) -> Vec<Vec<u8>> {
    std::fs::read_dir(fake.file().parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "png"))
        .map(|path| std::fs::read(path).unwrap())
        .collect()
}

async fn signed_in(fake: &Fake) -> Bots {
    fake.world().profile["avatar"] = json!("chosen on Discord");
    let bots = fake.bot();
    bots.add_discord(&SecretValue::new(TOKEN)).await.unwrap();
    bots
}

fn waits(bots: &Bots) -> Option<String> {
    bots.shown().bot?.discord?.picture_waits
}

async fn until(bots: &Bots, done: impl Fn() -> bool) {
    loop {
        let changed = bots.changed();
        if done() {
            return;
        }
        changed.await;
    }
}

// Dropping the losing future stops the worker, including its retry timer.
async fn running(bots: &Bots, scenario: impl std::future::Future<Output = ()>) {
    tokio::select! {
        biased;
        _ = bots.pictures() => panic!("picture worker stopped"),
        result = timeout(TRIPWIRE, scenario) => result.unwrap(),
    }
}

async fn refused(fake: &Fake, bots: &Bots, status: u16) {
    fake.world().picture_error = Some((status, json!({"retry_after": 0.5})));
    bots.set(&update(FIRST)).unwrap();
    let queued = waits(bots);
    running(bots, until(bots, || waits(bots) != queued)).await;
    assert!(waits(bots).is_some());
    uploaded(fake, &[FIRST]);
}

// Covers: saving behind a slow Discord and an old completion clearing the new save.
// Owner: picture worker
#[tokio::test]
async fn a_blocked_upload_does_not_block_or_overtake_the_next_save() {
    let fake = Fake::start().await;
    let bots = signed_in(&fake).await;
    let (started, held) = oneshot::channel();
    fake.world().hold_picture = Some(started);
    running(&bots, async {
        bots.set(&update(FIRST)).unwrap();
        let release = held.await.unwrap();
        // The sign-in deadline must not abandon a replacement already at Discord.
        let queued = waits(&bots);
        tokio::time::pause();
        // timing-ok: the clock is paused.
        tokio::time::sleep(Duration::from_secs(6)).await;
        tokio::time::resume();
        assert_eq!(waits(&bots), queued);
        bots.set(&update(NEXT)).unwrap();
        assert!(kept(&fake) == [NEXT]);
        assert!(waits(&fake.bots()).is_some());
        release.send(()).unwrap();
        until(&bots, || waits(&bots).is_none()).await;
    })
    .await;
    uploaded(&fake, &[FIRST, NEXT]);
    let expected = format!("data:image/png;base64,{}", STANDARD.encode(NEXT));
    assert!(fake.world().profile["avatar"] == expected);
}

// Covers: losing consent or forgetting Discord's deadline on restart.
// Owner: picture worker
#[tokio::test]
async fn rate_limit_survives_rename_and_restart() {
    let fake = Fake::start().await;
    let bots = signed_in(&fake).await;
    let start = Instant::now();
    refused(&fake, &bots, 429).await;
    bots.set(&BotSetParams::new(bots.bot_id(), Some("Pip".into()), None))
        .unwrap();
    drop(bots);
    let orphan = fake
        .file()
        .with_extension(format!("{}.png", uuid::Uuid::new_v4()));
    std::fs::write(&orphan, NEXT).unwrap();
    let bots = fake.bots();
    let _registry = crate::BotRegistry::new(bots.clone());
    assert!(kept(&fake) == [FIRST]);
    assert!(waits(&bots).is_some());
    running(&bots, until(&bots, || waits(&bots).is_none())).await;
    // timing-ok: Discord's minimum delay across restart, rounded down to whole milliseconds.
    assert!(start.elapsed() >= Duration::from_millis(499));
    uploaded(&fake, &[FIRST, FIRST]);
    assert_eq!(waits(&fake.bots()), None);
}

// Covers: a refused picture looping or never being retried after new consent.
// Owner: picture worker
#[tokio::test]
async fn permanent_refusal_waits_for_another_save() {
    let fake = Fake::start().await;
    let bots = signed_in(&fake).await;
    refused(&fake, &bots, 401).await;
    let bots = fake.bots();
    let reason = waits(&bots).unwrap();
    tokio::time::pause();
    running(&bots, async {
        tokio::time::advance(TRIPWIRE / 2).await;
        assert_eq!(waits(&bots), Some(reason));
        tokio::time::resume();
        bots.set(&update(NEXT)).unwrap();
        until(&bots, || waits(&bots).is_none()).await;
    })
    .await;
    uploaded(&fake, &[FIRST, NEXT]);
}

// Covers: uploading a stale picture after a new look, opt-out or removal.
// Owner: bot picture persistence
#[tokio::test]
async fn only_the_latest_consent_survives_a_wait() {
    for on_discord in [true, false] {
        let fake = Fake::start().await;
        let bots = signed_in(&fake).await;
        refused(&fake, &bots, 429).await;
        let mut newer = update(NEXT);
        newer.on_discord = on_discord;
        bots.set(&newer).unwrap();
        let bots = fake.bots();
        assert_eq!(waits(&bots).is_some(), on_discord);
        running(&bots, until(&bots, || waits(&bots).is_none())).await;
        if on_discord {
            uploaded(&fake, &[FIRST, NEXT]);
        } else {
            uploaded(&fake, &[FIRST]);
            fake.remove(&bots, Part::Discord).await;
            fake.world().profile["avatar"] = json!(null);
            bots.add_discord(&SecretValue::new(TOKEN)).await.unwrap();
            uploaded(&fake, &[FIRST, NEXT]);
        }
        assert!(kept(&fake) == [NEXT]);
    }
    for part in [Part::Discord, Part::Whole] {
        let fake = Fake::start().await;
        let bots = signed_in(&fake).await;
        refused(&fake, &bots, 503).await;
        fake.remove(&bots, part).await;
        let bots = fake.bots();
        if part == Part::Discord {
            bots.add_discord(&SecretValue::new(TOKEN)).await.unwrap();
            assert_eq!(waits(&bots), None);
            assert!(kept(&fake) == [FIRST]);
        } else {
            assert!(kept(&fake).is_empty());
        }
        uploaded(&fake, &[FIRST]);
    }
}

// Covers: applying a stale file or replacing a chosen avatar on first sign-in.
// Owner: bot setup
#[tokio::test]
async fn sign_in_fills_only_an_empty_profile_with_the_current_look() {
    for avatar in [json!(null), json!("existing")] {
        let fake = Fake::start().await;
        fake.world().profile["avatar"] = avatar.clone();
        let params = update(FIRST);
        let mut add = BotAddParams::new("Kit", params.look.unwrap());
        add.picture = params.picture;
        fake.bots().add(&add).unwrap();
        let bots = fake.bots();
        bots.add_discord(&SecretValue::new(TOKEN)).await.unwrap();
        if avatar.is_null() {
            uploaded(&fake, &[FIRST]);
        } else {
            uploaded(&fake, &[]);
        }
    }
    let any = || BotId::new("any");
    for replace in [BotSetParams::new(any(), None, Some(BotFace::Cat)), {
        let mut look = BotSetParams::new(any(), None, None);
        look.look = update(NEXT).look;
        look
    }] {
        let fake = Fake::start().await;
        let bots = signed_in(&fake).await;
        bots.set(&update(FIRST)).unwrap();
        bots.set(&replace).unwrap();
        assert_eq!(waits(&fake.bots()), None);
        assert!(kept(&fake).is_empty());
    }
}

// Covers: malformed updates partially changing the name, look or saved picture.
// Owner: bot setup
#[tokio::test]
async fn invalid_picture_saves_are_atomic() {
    let fake = Fake::start().await;
    let mut add = BotAddParams::new("Wrong", BotFace::Cat);
    add.picture = update(FIRST).picture;
    assert!(matches!(fake.bots().add(&add), Err(Refused::Picture(_))));
    assert!(fake.bots().shown().bot.is_none());
    let bots = signed_in(&fake).await;
    bots.set(&update(FIRST)).unwrap();
    let saved = bots.shown();
    let mut missing_look = update(NEXT);
    missing_look.look = None;
    let mut missing_picture = update(NEXT);
    missing_picture.picture = None;
    for mut invalid in [
        missing_look,
        missing_picture,
        update(b"not PNG"),
        update(&png(256, 255)),
        update(&NEXT[..NEXT.len() / 2]),
    ] {
        invalid.name = Some("Wrong".into());
        assert!(matches!(bots.set(&invalid), Err(Refused::Picture(_))));
        assert_eq!(bots.shown(), saved);
        assert!(kept(&fake) == [FIRST]);
    }
}
