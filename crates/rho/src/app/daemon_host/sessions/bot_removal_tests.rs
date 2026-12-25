use std::{path::Path, sync::Arc};

use super::*;
use crate::{
    app::{
        bot::test_support::{Fake, CHANNEL},
        daemon_host::{
            jobs::{JobRegistry, JobStore},
            sessions::{
                test_sessions::{isolated_delete_home, load, sessions_folder, Load, TEST_BUDGET},
                LoadedSession,
            },
        },
        pull_requests::ScriptedForge,
    },
    session::Session as StoredSession,
};

fn sessions(home: &Path, bots: Bots) -> Arc<Sessions> {
    let jobs = Arc::new(JobRegistry::open(JobStore::open(home).unwrap()));
    Sessions::with_bot(jobs, home, ScriptedForge::new(), Some(bots))
}

/// Whether nothing is left of `session`.
fn is_gone(sessions: &Sessions, home: &Path, session: &LoadedSession) -> bool {
    let saved = StoredSession::ids_on_disk(home).unwrap();
    !saved.contains(session.id.as_str())
        && !sessions.loaded().contains_key(&session.id)
        && sessions.jobs.get(&session.job).is_none()
}

// Covers: the conversations of a removed bot or channel kept, or another
// session deleted with them; their token left, or their words in the search
// index until the next merge that is due
// Owner: daemon bot removal
#[tokio::test]
async fn deleting_the_bot_ends_and_deletes_its_conversations() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let fake = Fake::start_in(home.clone()).await;
    let bots = fake.in_channel().await;
    // Kept, as the test's parent process looks for it.
    let mut root = sessions_folder(&home);
    root.disable_cleanup(true);
    let sessions = sessions(&home, bots.clone());
    let chat = load(&sessions, &root, Load::Saved).await;
    let earlier = load(&sessions, &root, Load::Saved).await;
    let talk = load(&sessions, &root, Load::Saved).await;
    let started = load(&sessions, &root, Load::Saved).await;
    bots.set_chat(&chat.id).unwrap();
    bots.set_session(CHANNEL, earlier.id.as_str()).unwrap();
    bots.set_session(CHANNEL, talk.id.as_str()).unwrap();
    // One that was deleted by hand stops nothing.
    let gone = SessionId::new();
    bots.set_session(CHANNEL, gone.as_str()).unwrap();

    let words_are_due = async || {
        let pending = sessions.on_store(clearing::pending).await.unwrap();
        pending.words_are_due
    };
    let removing = sessions.remove_of_bot(Part::Channel(CHANNEL));
    let removed = tokio::time::timeout(TEST_BUDGET, removing).await;
    removed.expect("the removal hung").unwrap();
    assert!(is_gone(&sessions, &home, &talk) && is_gone(&sessions, &home, &earlier));
    assert!(!is_gone(&sessions, &home, &chat));
    assert!(!words_are_due().await);
    assert!(fake.has_token());

    sessions.remove_of_bot(Part::Whole).await.unwrap();
    assert!(is_gone(&sessions, &home, &chat));
    assert!(!is_gone(&sessions, &home, &started));
    assert!(words_are_due().await);
    assert!(!fake.has_token() && bots.removal().is_none() && !bots.chat_folder().exists());
}

// Covers: a removal that Rho's end cut short, or that failed, forgotten; and
// the rest of it kept for one conversation that can't be deleted
// Owner: daemon bot removal
#[tokio::test]
async fn a_removal_is_finished_by_a_later_try() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let fake = Fake::start_in(home.clone()).await;
    let bots = fake.in_channel().await;
    // Kept, as the test's parent process looks for it.
    let mut root = sessions_folder(&home);
    root.disable_cleanup(true);
    let first = sessions(&home, bots.clone());
    let held = load(&first, &root, Load::Saved).await;
    let free = load(&first, &root, Load::Saved).await;
    first.loaded().remove(&free.id);
    let free_id = free.id.clone();
    drop(free);
    let free = free_id;
    bots.set_chat(&held.id).unwrap();
    bots.set_session(CHANNEL, free.as_str()).unwrap();
    bots.begin_removal(Part::Whole).await.unwrap();

    // The daemon that starts next, while another Rho has the chat open.
    let bots = fake.bots();
    let next = sessions(&home, bots.clone());
    let error = next.finish_removal(&bots).await.unwrap_err().to_string();
    assert!(error.contains(held.id.as_str()), "{error}");
    let saved = StoredSession::ids_on_disk(&home).unwrap();
    assert!(saved.contains(held.id.as_str()) && !saved.contains(free.as_str()));
    assert!(bots.chat_folder().exists() && bots.removal().is_some());

    first.loaded().remove(&held.id);
    drop(held);
    next.finish_removal(&bots).await.unwrap();
    assert!(StoredSession::ids_on_disk(&home).unwrap().is_empty());
    assert!(!bots.chat_folder().exists() && bots.removal().is_none());
}
