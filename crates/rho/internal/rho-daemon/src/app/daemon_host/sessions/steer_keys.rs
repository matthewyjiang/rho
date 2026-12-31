//! The steers a session knows by their idempotency key, which a steer sent
//! again with the key answers as, staging nothing, so a steer a client
//! sends again after a dropped connection applies once.
//!
//! A loaded session keeps every keyed steer it took, under the key's
//! [`KeyDigest`], for as long as it stays loaded. Each is also written on
//! the job's record of the turn it went to before the steer is answered
//! ([`super::super::jobs::JobRegistry::note_steer`]), so a later load, in
//! this daemon or a later one, starts out knowing the latest turn's keys: a
//! steer sent again after the session unloaded idle, or after a restart
//! that the turn continues across, still applies once. A steer sent again
//! to a session that is not loaded is answered from that record.

use std::collections::HashMap;

use rho_protocol::SteerId;
use tokio::sync::{Mutex, MutexGuard};

use super::{
    super::jobs::{JobRecord, SentSteer},
    KeyDigest,
};

/// The keyed steers a loaded session took, by their key's digest. Held
/// across staging a keyed steer, so one sent again meanwhile waits for the
/// first and answers as it does.
pub(super) struct SteerKeys(Mutex<HashMap<KeyDigest, SteerId>>);

impl SteerKeys {
    /// The keyed steers a session's load finds: those its job's latest turn
    /// took.
    pub(super) fn loaded(job: &JobRecord) -> Self {
        let keys = latest_turns(job)
            .map(|sent| (sent.digest.clone(), sent.steer.clone()))
            .collect();
        Self(Mutex::new(keys))
    }

    /// The steers by key, held until the guard drops.
    pub(super) async fn lock(&self) -> MutexGuard<'_, HashMap<KeyDigest, SteerId>> {
        self.0.lock().await
    }
}

/// The steer job `job`'s latest turn took under the key `digest` is of, if
/// it took one: what a steer sent again to a session that is not loaded
/// answers with.
pub(super) fn sent_in(job: &JobRecord, digest: &KeyDigest) -> Option<SteerId> {
    latest_turns(job)
        .find(|sent| sent.digest == *digest)
        .map(|sent| sent.steer.clone())
}

fn latest_turns(job: &JobRecord) -> impl Iterator<Item = &SentSteer> {
    job.turn.iter().flat_map(|turn| &turn.steer_keys)
}
