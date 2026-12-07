use std::sync::{Arc, Barrier};

use pretty_assertions::assert_eq;

use super::load_or_create;

fn host() -> String {
    "test-host".to_owned()
}

// Covers: the id made on first start is the one every later start reads,
// and the machine goes by its host name until a person names it.
// Owner: daemon identity store.
#[test]
fn the_identity_is_made_once_and_named_by_the_host_until_renamed() {
    let dir = tempfile::tempdir().unwrap();
    let first = load_or_create(dir.path(), host).unwrap();
    let again = load_or_create(dir.path(), || "renamed-host".to_owned()).unwrap();
    assert_eq!(
        (again.id.clone(), again.name),
        (first.id.clone(), "renamed-host".to_owned())
    );

    let named = format!("{{\"id\": \"{}\", \"name\": \"desk\"}}", first.id);
    std::fs::write(dir.path().join("identity.json"), named).unwrap();
    let renamed = load_or_create(dir.path(), host).unwrap();
    assert_eq!((renamed.id, renamed.name), (first.id, "desk".to_owned()));
}

// Covers: starts racing to make the first identity all end with the one
// that won, never two ids for one home.
// Owner: daemon identity store.
#[test]
fn concurrent_first_starts_agree_on_one_identity() {
    let dir = tempfile::tempdir().unwrap();
    let starts = 8;
    let barrier = Arc::new(Barrier::new(starts));
    let ids: Vec<_> = (0..starts)
        .map(|_| {
            let (dir, barrier) = (dir.path().to_owned(), Arc::clone(&barrier));
            std::thread::spawn(move || {
                barrier.wait();
                load_or_create(&dir, host).unwrap().id
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|start| start.join().unwrap())
        .collect();
    assert_eq!(ids, vec![ids[0].clone(); starts]);
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(left.len(), 1, "only identity.json is left: {left:?}");
}

// Covers: a file it cannot read stops the start rather than being
// replaced by a new id, which would orphan the machines that know this one.
// Owner: daemon identity store.
#[test]
fn an_unreadable_identity_is_an_error_not_a_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("identity.json");
    std::fs::write(&path, "{\"id\": \"not-a-uuid\"}").unwrap();
    assert!(load_or_create(dir.path(), host).is_err());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "{\"id\": \"not-a-uuid\"}"
    );
}
