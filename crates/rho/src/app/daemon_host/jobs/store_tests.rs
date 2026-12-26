use std::{fs, path::PathBuf};

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::JobStore;
use crate::app::{
    daemon_host::jobs::{
        HeldBy, JobId, JobRecord, JobState, OwedWord, QuestionState, SavedQuestion, SentSteer,
        TurnEnd, TurnRecord, Word,
    },
    mesh::addressed::{here, Addressed},
};

fn record(state: JobState) -> JobRecord {
    JobRecord {
        state,
        ..JobRecord::new_session(
            JobId::generate(),
            PathBuf::from("/work/workspace"),
            rho_sdk::SessionId::new(),
        )
    }
}

fn sorted(mut records: Vec<JobRecord>) -> Vec<JobRecord> {
    records.sort_by(|a, b| a.id.cmp(&b.id));
    records
}

// Covers: a record written and loaded back is the same record, the keyed
// steers of its turn among it, rewriting a record replaces it rather than
// adding a second, a removed record is gone and removing it again succeeds.
// Owner: daemon job store.
#[test]
fn records_round_trip_and_rewrites_replace_them() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let failed = record(JobState::Ended(TurnEnd::Failed(
        "provider refused the request".into(),
    )));
    let mut running = record(JobState::Running);
    running.turn = Some(TurnRecord {
        steer_keys: vec![SentSteer {
            digest: serde_json::from_value(serde_json::json!("digest")).unwrap(),
            steer: rho_protocol::SteerId::new("steer"),
        }],
        ..TurnRecord::starting(/*key*/ None)
    });
    store.write(&failed).unwrap();
    store.write(&running).unwrap();
    running.state = JobState::WaitingForInput;
    store.write(&running).unwrap();
    let removed = record(JobState::Idle);
    store.write(&removed).unwrap();
    store.remove(&removed.id).unwrap();
    store.remove(&removed.id).unwrap();

    assert_eq!(sorted(store.load().unwrap()), sorted(vec![failed, running]));
}

// Covers: reopening a 3.35 session and saving it again must not lose the
// repositories in its instructions, invent one outside its workspace or
// overwrite an explicit mapping from a newer daemon.
// Owner: daemon job store.
#[test]
fn a_folder_keeps_its_original_repositories_across_upgrade() {
    use crate::worktree::Placed;

    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let origin = home.path().join("projects");
    let mut job = record(JobState::Idle);
    job.worktree = Some(rho_protocol::SessionWorktree {
        branch: "rho/worker".into(),
        path: job.workspace.clone(),
        origin: origin.clone(),
    });
    let path = store.path_of(&job.id);
    let mut saved = serde_json::to_value(&job).unwrap();
    saved["worktree_repos"] = serde_json::json!([
        "api",
        "src/web",
        "",
        ".",
        "../other",
        "src/../other",
        "a/b/c",
        home.path()
    ]);
    fs::write(&path, saved.to_string()).unwrap();
    let loaded = store.load().unwrap().remove(0);
    store.write(&loaded).unwrap();
    let expected = ["api", "src/web"].map(|place| Placed {
        repository: origin.join(place),
        place: place.into(),
    });
    assert_eq!(
        store.load().unwrap().remove(0).worktrees_of,
        expected.to_vec()
    );

    let outside = Placed {
        repository: home.path().join("other/api"),
        place: "api".into(),
    };
    saved["worktrees_of"] = serde_json::json!([outside]);
    fs::write(path, saved.to_string()).unwrap();
    assert_eq!(store.load().unwrap().remove(0).worktrees_of, vec![outside]);
}

// Covers: files that are not a record named for its own id (not JSON, not a
// record, named for another job) are skipped without hiding the valid
// records, and files that are not record files at all (an interrupted
// write's temp file, a stray note) are ignored; a new store holds no
// records.
// Owner: daemon job store.
#[test]
fn unreadable_record_files_are_skipped() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    assert_eq!(store.load().unwrap(), Vec::new());

    let kept = record(JobState::Ended(TurnEnd::Completed));
    store.write(&kept).unwrap();
    let dir = home.path().join("jobs");
    let misnamed = serde_json::to_vec(&record(JobState::Idle)).unwrap();
    for (name, contents) in [
        (
            format!("{}.json", JobId::generate()),
            b"{ not json".to_vec(),
        ),
        (
            format!("{}.json", JobId::generate()),
            b"{\"id\": 3}".to_vec(),
        ),
        (format!("{}.json", JobId::generate()), misnamed),
        ("not-a-job.json".to_owned(), b"{}".to_vec()),
        (format!(".{}.json.0123.tmp", kept.id), b"{".to_vec()),
        ("notes.txt".to_owned(), b"hello".to_vec()),
    ] {
        fs::write(dir.join(name), contents).unwrap();
    }

    assert_eq!(store.load().unwrap(), vec![kept]);
}

// Covers: a subagent run's worktree, kept on its subject, loads back there
// and not as the record's own `worktree`, which only a session job's
// worktree is: one the daemon owns, prunes, and restores; and a run its
// parent's agent runtime started loads back as one, so a restart keeps its
// role, while Rho's run, whose record leaves `started_by` out as records
// before it did, loads back as Rho's.
// Owner: daemon job store.
#[test]
fn a_subagent_runs_worktree_and_starter_load_back_as_its_own() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let worktree = rho_protocol::SessionWorktree {
        branch: "rho/run".into(),
        path: PathBuf::from("/home/.rho/worktrees/run"),
        origin: PathBuf::from("/work/repository"),
    };
    let run = JobRecord::new_subagent(
        JobId::generate(),
        PathBuf::from("/home/.rho/worktrees/run"),
        /*session*/ None,
        "run".into(),
        Some(worktree),
    );
    let runtime_child = JobRecord::new_runtime_child(
        JobId::generate(),
        PathBuf::from("/work"),
        Some(rho_sdk::SessionId::new()),
        "child".into(),
    );
    store.write(&run).unwrap();
    store.write(&runtime_child).unwrap();

    assert_eq!(
        sorted(store.load().unwrap()),
        sorted(vec![run, runtime_child])
    );
}

// Covers: a record names this daemon's sessions by bare id, as records did
// before machines could be linked: a file an earlier rho wrote loads with
// each starter, reporter and question holder as this daemon's session, and
// the file this rho writes back is the same, so an earlier rho reads it too.
// A session of another machine keeps its whole address. A miss loses a
// starter's notice, a reporting session's word or a question's holder
// across an upgrade or a downgrade.
// Owner: daemon job store.
#[test]
fn records_name_this_daemons_sessions_by_bare_id_and_another_machines_by_address() {
    let home = TempDir::new().unwrap();
    let store = JobStore::open(home.path()).unwrap();
    let id = JobId::generate();
    let earlier = serde_json::json!({
        "id": id,
        "kind": "session",
        "session": "worker",
        "state": "idle",
        "workspace": "/work",
        "parent": null,
        "created_at": 1,
        "updated_at": 2,
        "turn": { "id": "turn", "began": true, "starter": "lead" },
        "word": { "starter": "lead", "word": "working" },
        "reports_to": "lead",
        "questions": [{
            "id": "question",
            "arguments": {},
            "ask": "Which color?",
            "state": "open",
            "held_by": { "session": "lead", "passed_by": "worker" },
        }],
    });
    let path = home.path().join("jobs").join(format!("{id}.json"));
    fs::write(&path, serde_json::to_vec(&earlier).unwrap()).unwrap();
    let mut expected = JobRecord::new_session(
        id,
        PathBuf::from("/work"),
        rho_sdk::SessionId::from_string("worker").unwrap(),
    );
    expected.created_at = 1;
    expected.updated_at = 2;
    expected.turn = Some(TurnRecord {
        id: rho_protocol::TurnId::new("turn"),
        began: true,
        starter: Some(here("lead")),
        ..TurnRecord::starting(/*key*/ None)
    });
    expected.word = Some(OwedWord {
        starter: here("lead"),
        word: Word::Working,
    });
    expected.reports_to = Some(here("lead"));
    expected.questions = vec![SavedQuestion {
        id: serde_json::from_value(serde_json::json!("question")).unwrap(),
        arguments: serde_json::json!({}),
        ask: "Which color?".into(),
        state: QuestionState::Open {
            held_by: Some(HeldBy {
                session: here("lead"),
                passed_by: Some(here("worker")),
            }),
        },
    }];

    let loaded = store.load().unwrap();
    store.write(&expected).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut elsewhere = expected.clone();
    let mac = rho_protocol::DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
    elsewhere.reports_to = Some(Addressed::There(rho_protocol::SessionAddress::new(
        mac,
        rho_protocol::SessionId::new("lead"),
    )));
    store.write(&elsewhere).unwrap();

    assert_eq!(
        (loaded, written, store.load().unwrap()),
        (vec![expected], earlier, vec![elsewhere])
    );
}
