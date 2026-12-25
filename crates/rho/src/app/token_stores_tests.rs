use pretty_assertions::assert_eq;
use rho_providers::credentials::CredentialStoreBackend::{File, Os};

use super::*;

// Covers: a new token goes to the store the daemon reads, not to the one this
// shell chose, and a revoked one is taken from that one too, and from every
// store where one that reads does not say which.
// Owner: app::token_stores.
#[test]
fn the_store_that_is_read_comes_first() {
    let backends = |read: &[Option<CredentialStoreBackend>], own| {
        TokenStores::read_by(PathBuf::new(), read.iter().copied(), own).backends
    };
    assert_eq!(
        [
            backends(&[], File),
            backends(&[Some(Os)], File),
            backends(&[Some(Os), Some(File), Some(Os)], File),
            backends(&[Some(File)], File),
            backends(&[None, Some(File)], File),
        ],
        [
            vec![File],
            vec![Os, File],
            vec![Os, File],
            vec![File],
            vec![File, Os]
        ]
    );
}
