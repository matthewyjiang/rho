//! A save in progress must not become a reset, a shared edit or an undo target.

use std::fs;

use pretty_assertions::assert_eq;

use super::{
    tests::{edit, get, id, store, timeout, TIMEOUT},
    *,
};
use crate::settled_file::clock;

const PREFIX: &str = "[web_search]\nmode = 'off'\n";
const OUTPUT: &str = "output.max_output_bytes";

async fn following(home: &Path) -> (SharedStore, SharedStopParams, SharedItem) {
    fs::write(
        home.join("config.toml"),
        format!(
            "{PREFIX}[output]\nmax_output_bytes = 48000\n[questionnaire]\ntimeout_seconds = 40\n"
        ),
    )
    .unwrap();
    let store = store(home);
    let writer = store.start().await.unwrap().writer.unwrap();
    for (key, n) in [(OUTPUT, 32000), (TIMEOUT, 50)] {
        let initial = get(&store, key).await;
        let local = initial.local.as_ref().unwrap().value.clone();
        let base = store.set(edit(&writer, &initial, local)).await.unwrap();
        let changed = vec![SettingChange::Set {
            key: base.item.clone(),
            value: SettingValue::Integer(n),
        }];
        let item = store.set(edit(&writer, &base, changed)).await.unwrap();
        assert_eq!(item.status, SharedStatus::Following);
    }
    let mut undo = SharedStopParams::new(writer);
    undo.undo = true;
    let item = get(&store, TIMEOUT).await;
    (store, undo, item)
}

async fn incoming(store: &SharedStore, item: &SharedItem) -> Result<(), RpcError> {
    let peer = SharedWriter::new(id(), "peer".into());
    let next = records::stamp(
        &item.records,
        peer.clone(),
        item.item.clone(),
        item.records[0].counts.clone(),
        timeout(70),
        vec![],
    )
    .unwrap();
    store.receive(&peer.machine, vec![next]).await
}

fn keep_saving(path: &Path, partial: &'static str) {
    fs::write(path, partial).unwrap();
    let path = path.to_owned();
    let mut step = 0;
    clock::on_pause(move |_| {
        let previous = fs::read_to_string(&path).unwrap();
        assert_eq!(previous.split('#').next().unwrap(), partial);
        step += 1;
        fs::write(&path, format!("{partial}# {step}\n")).unwrap();
    });
}

#[tokio::test]
async fn an_unfinished_save_blocks_changes_and_undo_but_not_stop() {
    for partial in ["", PREFIX] {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config.toml");
        let (store, undo, item) = following(home.path()).await;
        let complete = fs::read(&path).unwrap();
        let offer = store.offer().await.unwrap();
        let original = store.get().await.unwrap();
        let (_, checked) = store.read().await.unwrap();
        keep_saving(&path, partial);
        assert!(matches!(store.read().await, Err(ReadError::StillSaving(_))));
        let one_wait = fs::read(&path).unwrap();
        keep_saving(&path, partial);
        let proposed = timeout(90);
        let (write, open) = tokio::join!(
            biased;
            checked.write(&store.config, &item.item, &proposed, /*recovery*/ None),
            store.config.config_to_open(),
        );
        assert!(matches!(write, Err(ReadError::StillSaving(_))));
        assert!(open.is_err());
        assert_eq!(fs::read(&path).unwrap(), one_wait);
        for error in [
            incoming(&store, &item).await.unwrap_err(),
            store
                .set(edit(&undo.writer, &item, timeout(80)))
                .await
                .unwrap_err(),
            store.get().await.unwrap_err(),
            store.stop(undo.clone()).await.unwrap_err(),
        ] {
            assert_eq!(error.error_code(), Some(ErrorCode::ConfigConflict));
        }
        assert_eq!(store.offer().await.unwrap(), offer);
        let written = fs::read_to_string(&path).unwrap();
        assert_eq!(written.split('#').next().unwrap(), partial);
        clock::on_pause(|_| {});
        fs::write(&path, complete).unwrap();
        assert_eq!(store.get().await.unwrap(), original);
        assert!(store.stop(undo).await.unwrap().skipped.is_empty());
        assert_eq!(get(&store, TIMEOUT).await.local.unwrap().value, timeout(40));
        assert!(fs::read_to_string(&path).unwrap().contains("48000"));

        let writer = store.start().await.unwrap().writer.unwrap();
        keep_saving(&path, partial);
        store.stop(SharedStopParams::new(writer)).await.unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), partial);
        assert!(store.offer().await.unwrap().writer.is_none());
        clock::on_pause(|_| {});
    }
}

#[tokio::test]
async fn a_pause_past_the_wait_does_not_share_or_undo_missing_values() {
    for finish in [false, true] {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("config.toml");
        let (store, undo, item) = following(home.path()).await;
        let complete = fs::read(&path).unwrap();
        let offer = store.offer().await.unwrap();
        fs::write(&path, PREFIX).unwrap();
        assert_eq!(store.offer().await.unwrap(), offer);
        assert_eq!(get(&store, TIMEOUT).await.status, SharedStatus::Override);
        assert_eq!(store.offer().await.unwrap(), offer);
        incoming(&store, &item).await.unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), PREFIX);
        if finish {
            fs::write(&path, complete).unwrap();
            let resumed = get(&store, TIMEOUT).await;
            assert_eq!(resumed.status, SharedStatus::Following);
            assert_eq!(resumed.local.unwrap().value, timeout(70));
            assert_eq!(get(&store, OUTPUT).await.status, SharedStatus::Following);
        } else {
            assert_eq!(
                store.stop(undo).await.unwrap().skipped,
                vec![SettingKey::new(OUTPUT), SettingKey::new(TIMEOUT)]
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), PREFIX);
        }
    }
}

thread_local! {
    static STRAND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(in crate::app::daemon_host) fn replace(
    path: &Path,
    read: Option<&str>,
    text: &str,
) -> Result<crate::config_writer::Replacement, crate::config_writer::ReplaceError> {
    if STRAND.replace(false) {
        let kept = path.with_extension("backup");
        fs::rename(path, &kept).unwrap();
        return Err(crate::config_writer::ReplaceError::Stranded {
            kept,
            error: std::io::Error::other("could not put it back"),
        });
    }
    crate::settled_file::replace(path, read, text)
}

#[tokio::test]
async fn a_displaced_file_stays_visible_until_a_person_chooses() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("config.toml");
    let kept = path.with_extension("backup");
    let (first, undo, item) = following(home.path()).await;
    let saved = fs::read(&path).unwrap();
    STRAND.set(true);
    first
        .set(edit(&undo.writer, &item, timeout(60)))
        .await
        .unwrap();
    let offer = first.offer().await.unwrap();
    let mut restarted = store(home.path());
    restarted.machine = first.machine;
    for error in [
        restarted.get().await.unwrap_err(),
        restarted.stop(undo.clone()).await.unwrap_err(),
    ] {
        assert_eq!(error.error_code(), Some(ErrorCode::ConfigConflict));
        assert!(error.message.contains(&kept.display().to_string()));
        assert!(error.message.contains(&path.display().to_string()));
    }
    assert!(!path.exists());
    assert_eq!(restarted.offer().await.unwrap(), offer);
    fs::copy(&kept, &path).unwrap();
    let blocked = get(&restarted, TIMEOUT).await;
    assert!(
        matches!(&blocked.status, SharedStatus::Invalid { message } if message.contains(&kept.display().to_string()))
    );
    assert_eq!(get(&restarted, TIMEOUT).await, blocked);
    assert_eq!(
        get(&restarted, OUTPUT).await.status,
        SharedStatus::Following
    );
    let peer = SharedWriter::new(id(), "peer".into());
    let consent = SharedOverride::new(undo.writer.clone(), blocked.local.clone().unwrap());
    let mut next = records::stamp(
        &blocked.records,
        peer.clone(),
        item.item.clone(),
        blocked.records[0].counts.clone(),
        timeout(70),
        vec![consent],
    )
    .unwrap();
    let (state, snapshot) = restarted.read().await.unwrap();
    fs::rename(&path, path.with_extension("moved")).unwrap();
    let error = restarted
        .accept(
            state,
            snapshot,
            item.item.clone(),
            vec![next.clone()],
            apply::Source::Approved,
        )
        .await
        .unwrap_err();
    assert_eq!(error.error_code(), Some(ErrorCode::ConfigConflict));
    assert!(restarted
        .get()
        .await
        .unwrap_err()
        .message
        .contains(&kept.display().to_string()));
    assert_eq!(restarted.offer().await.unwrap(), offer);
    fs::copy(&kept, &path).unwrap();
    next.through.insert(peer.machine);
    let (state, snapshot) = restarted.read().await.unwrap();
    let held = restarted
        .accept(
            state,
            snapshot,
            item.item,
            vec![next.clone()],
            apply::Source::Link,
        )
        .await
        .unwrap();
    assert_eq!(held.status, blocked.status);
    assert_eq!(held.records, vec![next.clone()]);
    assert_eq!(fs::read(&path).unwrap(), saved);
    let accepted = restarted
        .set(SharedSetParams::Deliver {
            writer: undo.writer,
            record: next,
        })
        .await
        .unwrap();
    assert_eq!(accepted.status, SharedStatus::Following);
    assert_eq!(accepted.local.unwrap().value, timeout(70));
    assert_eq!(fs::read(&kept).unwrap(), saved);
}
