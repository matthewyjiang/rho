use std::{
    fs,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::Arc,
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    ContentBlock, DeleteWork, PromptAuthor, SessionDeleteParams, SessionPromptParams,
};
use rho_sdk::{CancellationToken, SessionId};

use super::{
    super::{
        acp_turns::{settings::tests::claude_code, AcpTurns},
        engine::Engine,
        job_record::SessionJobRecord,
        open::OpenedSession,
        reopen::FirstTurn,
        test_sessions::{
            isolated_delete_home, load, load_budgeted, opened_unadded, prompts_shown,
            sessions_folder, Load, TEST_BUDGET,
        },
        Sessions,
    },
    Progress,
};
use crate::{
    app::{
        agent_binding::CapacityClass,
        daemon_host::{
            jobs::{JobId, JobRecord, JobRegistry, JobStore, Presence, StoreGate},
            wire::session_to_wire,
        },
        pull_requests::ScriptedForge,
        row_locations,
        session_runtime::HangUntilCancel,
    },
    caller_context::CallerContext,
    session::{clearing, search_index, Session as StoredSession, SessionOrigin},
};

// Covers: a session deleted without the daemon loses its job, though the
// daemon already hid it as one whose files are away; and the job of one an
// older Rho left behind so loses its text at the upgrade, but not its limit.
// Owner: what the daemon keeps of a session.
#[tokio::test]
async fn a_session_deleted_elsewhere_leaves_no_text_in_its_job() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let root = tempfile::Builder::new()
        .prefix("sessions")
        .rand_bytes(0)
        .tempdir_in(&home)
        .unwrap();
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(&home).unwrap())),
        &home,
        ScriptedForge::new(),
    );
    let deleted = load(&sessions, &root, Load::Saved).await;
    let id = deleted.id.clone();
    let job = deleted.job.clone();
    sessions.loaded().remove(&id);
    drop(deleted);
    StoredSession::delete_exact(id.as_str(), Default::default()).unwrap();
    sessions.forget_deleted().await;
    assert!(sessions.jobs.get(&job).is_some());
    let gone = sessions
        .on_store(crate::session::clearing::pending)
        .await
        .unwrap()
        .gone;
    sessions.clear_texts(gone).await.unwrap();
    assert!(sessions.jobs.get(&job).is_none());

    let kept = JobRecord {
        grant_limit: Some(CallerContext::ROOT),
        presence: Presence::Away,
        ..JobRecord::new_session(JobId::generate(), home.clone(), SessionId::new())
    };
    let left = JobRecord {
        title: Some("needle".into()),
        ..kept.clone()
    };
    sessions.jobs.register(left).unwrap();
    sessions.clear_leftovers().await.unwrap();
    assert_eq!(sessions.jobs.get(&kept.id), Some(kept));
    // The test's parent process looks for it.
    let _ = root.keep();
}

// Covers: the jobs of all sessions lose their last outcome and reports because
// the whole sessions folder is away at the first start, as on a drive that
// isn't mounted, or because a session is saved in its place meanwhile; or a
// start makes an index where nothing was saved.
// Owner: what the daemon keeps of a session.
#[tokio::test]
async fn nothing_is_cleared_while_the_sessions_folder_is_away() {
    let home = tempfile::TempDir::new().unwrap();
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(home.path()).unwrap())),
        home.path(),
        ScriptedForge::new(),
    );
    let away = JobRecord {
        title: Some("kept".into()),
        presence: Presence::Away,
        ..JobRecord::new_session(JobId::generate(), home.path().into(), SessionId::new())
    };
    sessions.jobs.register(away.clone()).unwrap();
    let start = || Progress {
        logs_hold_text: true,
        skips_leftovers: false,
    };
    sessions.clear_deleted(&mut start()).await.unwrap();
    assert_eq!(sessions.jobs.get(&away.id), Some(away.clone()));
    assert!(!home.path().join("sessions").exists());

    let root = tempfile::Builder::new()
        .prefix("sessions")
        .rand_bytes(0)
        .tempdir_in(&home)
        .unwrap();
    load(&sessions, &root, Load::Saved).await;
    sessions.clear_deleted(&mut start()).await.unwrap();
    assert_eq!(sessions.jobs.get(&away.id), Some(away));
}

/// The files under `folder`, at any depth, that hold `text`.
fn holding(folder: &Path, text: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(holding(&path, text));
        } else if fs::read(&path).is_ok_and(|bytes| {
            let mut windows = bytes.windows(text.len());
            windows.any(|window| window == text.as_bytes())
        }) {
            found.push(path);
        }
    }
    found
}

/// What the disk does as the delete removes the job, and who clears after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Removal {
    Works,
    FailsThenSameDaemon,
    FailsThenNextDaemon,
    /// The daemon is killed before it, so the next one clears.
    KilledBefore,
}

// Covers: a session deleted while its turn, its prompt accepted, waits for a
// slot leaves nothing of the message that the delete's cancel keeps: no job file,
// transcript, or row in the session or the search index, also when the job's
// file goes only at a later try, by this daemon or the next.
// Owner: daemon session delete.
#[tokio::test]
async fn a_delete_while_an_accepted_prompt_waits_leaves_nothing() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let root = sessions_folder(&home);
    let start = || Progress {
        logs_hold_text: true,
        skips_leftovers: false,
    };
    for removal in [
        Removal::Works,
        Removal::FailsThenSameDaemon,
        Removal::FailsThenNextDaemon,
        Removal::KilledBefore,
    ] {
        let (gate, store) = StoreGate::before(JobStore::open(&home).unwrap());
        let sessions = Sessions::new(
            Arc::new(JobRegistry::open(store)),
            &home,
            ScriptedForge::new(),
        );
        let budget = sessions.subagents.concurrency();
        budget.set_total(Some(NonZeroUsize::MIN));
        let never = CancellationToken::new();
        let _only_slot = budget.join(CapacityClass::Rho).acquire(&never).await;
        let session = load_budgeted(&sessions, &root).await;
        sessions.jobs.set_title(&session.job, "needleword");
        let sent = sessions.prompt(SessionPromptParams {
            author: PromptAuthor::Person,
            session: session_to_wire(session.id.clone()),
            content: vec![ContentBlock::Text {
                text: "needleword".into(),
            }],
            timeout_ms: None,
            environment: std::iter::empty::<(String, String)>().collect(),
            idempotency_key: None,
            grant: None,
        });
        // Answered while its turn waits for the slot.
        let sent = tokio::time::timeout(TEST_BUDGET, sent)
            .await
            .expect("the daemon answers the prompt");
        sessions.jobs.saved(&session.job).await;
        let killed = async {
            match removal {
                Removal::Works => {}
                Removal::FailsThenSameDaemon | Removal::FailsThenNextDaemon => gate.fail(),
                Removal::KilledBefore => {
                    gate.hang_removals();
                    return gate.reached_by_a_removal().await;
                }
            }
            std::future::pending().await
        };
        let delete = sessions.delete(SessionDeleteParams {
            session: session_to_wire(session.id.clone()),
            unless_attached: false,
            work: DeleteWork::Stop,
        });
        let deleted = tokio::time::timeout(TEST_BUDGET, async {
            tokio::select! {
                biased;
                () = killed => true,
                deleted = delete => deleted.is_ok(),
            }
        })
        .await
        .expect("the delete ends");
        // Or there was nothing to leave behind.
        assert_eq!(
            (sent.is_ok(), deleted, prompts_shown(&session)),
            (true, true, 1),
            "{removal:?}"
        );
        let jobs = JobStore::open(&home).unwrap().load().unwrap().len();
        assert_eq!(jobs, usize::from(removal != Removal::Works), "{removal:?}");
        drop(session);

        let next;
        let daemon = match removal {
            Removal::Works | Removal::FailsThenSameDaemon => {
                gate.mend();
                &sessions
            }
            Removal::FailsThenNextDaemon | Removal::KilledBefore => {
                let store = JobStore::open(&home).unwrap();
                let jobs = Arc::new(JobRegistry::open(store));
                next = Sessions::new(jobs, &home, ScriptedForge::new());
                &next
            }
        };
        daemon.clear_deleted(&mut start()).await.unwrap();
        // A transcript or a row left behind would be in the search from here.
        daemon
            .on_store(|root| {
                search_index::refresh(
                    &mut search_index::open(root)?,
                    root,
                    /*reconcile*/ true,
                    row_locations,
                    &CancellationToken::new(),
                )?;
                clearing::empty_logs(root)
            })
            .await
            .unwrap();
        assert_eq!(
            (
                holding(&home, "needleword"),
                daemon.jobs.list().len(),
                JobStore::open(&home).unwrap().load().unwrap().len(),
            ),
            (Vec::new(), 0, 0),
            "{removal:?}"
        );
        // Lets a removal that hangs go on.
        gate.mend();
    }
    // The test's parent process looks for it.
    let _ = root.keep();
}

// Covers: a new session another runtime's agent runs, whose file is there as
// soon as it opens, is refused as it is added, as when the daemon stops
// meanwhile. It leaves no job, file or index row, and its entry of what is to
// clear goes with the next words. Otherwise a session nobody got stays listed,
// or its folder's name stays for good.
// Owner: what the daemon keeps of a session.
#[tokio::test]
async fn a_new_session_refused_as_it_is_added_leaves_nothing() {
    let Some(home) = isolated_delete_home() else {
        return;
    };
    let root = tempfile::TempDir::new().unwrap();
    let sessions = Sessions::new(
        Arc::new(JobRegistry::open(JobStore::open(&home).unwrap())),
        &home,
        ScriptedForge::new(),
    );
    let turns = AcpTurns::create(
        SessionId::new(),
        root.path().to_owned(),
        claude_code(root.path()),
        SessionOrigin::Daemon.into(),
    )
    .unwrap();
    let job = JobRecord::new_session(
        JobId::generate(),
        root.path().to_owned(),
        turns.session_id().clone(),
    );
    let (_, opened) = opened_unadded(
        &sessions,
        &root,
        Load::Unsaved,
        Arc::new(HangUntilCancel),
        /*parent*/ None,
    )
    .await;
    let opened = OpenedSession {
        engine: Engine::Acp(Box::new(turns)),
        ..opened
    };
    // Its files, index rows and entries of what is to clear, and the jobs.
    let kept = || {
        let index = rusqlite::Connection::open(home.join("sessions/index.sqlite3")).unwrap();
        let count = |table: &str| {
            let sql = format!("select count(*) from {table}");
            index.query_row(&sql, [], |row| row.get::<_, usize>(0))
        };
        (
            StoredSession::ids_on_disk(&home).unwrap().len(),
            count("sessions").unwrap(),
            count("to_clear").unwrap(),
            sessions.jobs.list().len(),
        )
    };
    assert_eq!(kept(), (1, 1, 0, 0));

    sessions.stopping.cancel();
    let added = sessions
        .add(SessionJobRecord::Register(job), opened, FirstTurn::Daemon)
        .await;

    assert!(added.is_err());
    assert_eq!(kept(), (0, 0, 1, 0));
    let gone = sessions.on_store(clearing::pending).await.unwrap().gone;
    sessions.clear_texts(gone).await.unwrap();
    sessions
        .on_store(|root| clearing::clear_words(root, &CancellationToken::new()))
        .await
        .unwrap();
    assert_eq!(kept(), (0, 0, 0, 0));
}
