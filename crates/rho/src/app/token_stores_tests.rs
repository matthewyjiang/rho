use pretty_assertions::assert_eq;
use rho_providers::credentials::CredentialStoreBackend::{File, Os};

use super::*;

// Covers: a new token goes to the store the daemon reads, not to the one this
// shell chose, and a revoked one is taken from that one too.
// Owner: app::token_stores.
#[test]
fn the_store_that_is_read_comes_first() {
    let backends = |read: &[CredentialStoreBackend], own| {
        TokenStores::first_of(PathBuf::new(), read.iter().copied(), own).backends
    };
    assert_eq!(
        [
            backends(&[], File),
            backends(&[Os], File),
            backends(&[Os, File, Os], File),
            backends(&[File], File),
        ],
        [vec![File], vec![Os, File], vec![Os, File], vec![File]]
    );
}
