use pretty_assertions::assert_eq;
use rho_providers::credentials::MemoryCredentialStore;
use tempfile::TempDir;

use super::*;
use crate::app::mcp_server::Settings;

// Covers: a server that closes gives its watches up while its process still
// runs, so the daemon started in its place keeps them, and a change it still
// makes after does not overwrite that one's.
// Owner: webhook watches, at a daemon's restart.
#[tokio::test]
async fn a_closed_server_leaves_its_watches_to_the_next() {
    let root = TempDir::new().unwrap();
    let dir = root.path().join("mcp-serve");
    let open = || {
        let terms = Settings {
            name: Some("test".to_owned()),
            max_depth: Some(1),
            ..Settings::default()
        }
        .resolve(/*config*/ None);
        let accounts = Accounts::at(
            Arc::new(MemoryCredentialStore::default()),
            root.path().to_owned(),
        );
        Watches::open(
            DaemonControl::within_daemon(),
            accounts,
            &terms,
            dir.clone(),
        )
        .unwrap()
    };
    let WatchMode::On(first) = open() else {
        panic!("the lock is free");
    };
    assert!(matches!(open(), WatchMode::Off(WhyOff::KeptElsewhere)));

    first.close();

    assert!(matches!(open(), WatchMode::On(_)));
    let saved = std::fs::read(dir.join("watches.json")).unwrap();
    let mut late = lock(&first.state).book.snapshot();
    late.seq = u64::MAX;
    late.file.max_watches = Some(7);
    assert!(first.writer.write_now(&late).is_err());
    assert_eq!(std::fs::read(dir.join("watches.json")).unwrap(), saved);
}
