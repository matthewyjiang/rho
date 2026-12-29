//! A grant outliving the WebSocket must keep checking the exact token that opened it.
use crate::app::{
    daemon_http::{bridge_store, tokens::DaemonTokenSet},
    http_guard::sha256_hex,
    mcp_server::token_store,
};
use std::{path::PathBuf, sync::Arc};

#[derive(PartialEq, Eq)]
pub(super) struct Device {
    pub(super) home: PathBuf,
    pub(super) name: String,
    pub(super) generation: String,
}

impl Device {
    pub(super) async fn valid(self: &Arc<Self>) -> bool {
        let device = Arc::clone(self);
        tokio::task::spawn_blocking(move || device.load().is_some_and(|set| device.current(&set)))
            .await
            .unwrap_or(false)
    }

    pub(super) fn load(&self) -> Option<DaemonTokenSet> {
        let store = bridge_store::open_recorded(&self.home).ok()??;
        token_store::load_if_present(store.as_ref()).ok().flatten()
    }

    pub(super) fn current(&self, set: &DaemonTokenSet) -> bool {
        set.secret_hash(&self.name)
            .is_some_and(|hash| sha256_hex(hash) == self.generation)
    }
}
