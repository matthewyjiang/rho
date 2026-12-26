use std::path::PathBuf;

use pretty_assertions::assert_eq;
use tempfile::TempDir;

use super::RecordWriter;
use crate::app::daemon_host::jobs::{JobId, JobRecord, JobStore, StoreGate};

fn titled(record: &JobRecord, title: &str) -> JobRecord {
    JobRecord {
        title: Some(title.into()),
        ..record.clone()
    }
}

fn job() -> JobRecord {
    JobRecord::new_session(
        JobId::generate(),
        PathBuf::from("/work"),
        rho_sdk::SessionId::new(),
    )
}

/// What a queued step does to the job's file.
#[derive(Clone, Copy)]
enum Step {
    Write(&'static str),
    Remove,
}

// Covers: changes queued while an earlier write of the same job is stuck
// leave the newest on disk, not the stuck one or one between, and write no
// more than that; a removal
// is the last word, whether it was queued behind a write under way or
// behind one still queued.
// Owner: daemon job record writer.
#[tokio::test]
async fn the_newest_change_of_a_job_is_the_one_on_disk() {
    use Step::{Remove, Write};
    let cases: [(&str, &[Step], Option<&str>); 3] = [
        ("newer writes", &[Write("2"), Write("3")], Some("3")),
        ("a removal behind a write under way", &[Remove], None),
        ("a removal in place of a write", &[Write("2"), Remove], None),
    ];
    for (name, steps, expected) in cases {
        let home = TempDir::new().unwrap();
        let store = JobStore::open(home.path()).unwrap();
        let (gate, gated) = StoreGate::before(store.clone());
        let writer = RecordWriter::new(gated);
        let record = job();
        let hanging = gate.hang(None);
        writer.write(&titled(&record, "1"));
        gate.reached_by(&record.id).await;
        for step in steps {
            match step {
                Write(title) => writer.write(&titled(&record, title)),
                Remove => writer.remove(&record.id),
            }
        }
        let saved = writer.saved(&record.id);
        drop(hanging);
        saved.result().await.unwrap();

        let titles: Vec<_> = store
            .load()
            .unwrap()
            .into_iter()
            .map(|record| record.title)
            .collect();
        assert_eq!(
            (titles, gate.arrivals().len()),
            (
                expected
                    .map(|title| Some(title.to_owned()))
                    .into_iter()
                    .collect(),
                2
            ),
            "{name}"
        );
    }
}

// Covers: a flush, and the writer's drop, end only once every job's queued
// change is on disk.
// Owner: daemon job record writer.
#[test]
fn nothing_queued_is_lost_at_the_end() {
    let queued = 32;
    let ends: [fn(RecordWriter) -> Option<RecordWriter>; 2] = [
        |writer| {
            writer.flush_blocking();
            Some(writer)
        },
        |writer| {
            drop(writer);
            None
        },
    ];
    let counts = ends.map(|end| {
        let home = TempDir::new().unwrap();
        let store = JobStore::open(home.path()).unwrap();
        let writer = RecordWriter::new(store.clone());
        for _ in 0..queued {
            writer.write(&job());
        }
        // A writer that was only flushed lives on while the folder is read.
        let _flushed = end(writer);
        store.load().unwrap().len()
    });
    assert_eq!(counts, [queued, queued]);
}
