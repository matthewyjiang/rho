//! `rho/hooks/file/*`: the user's hooks file as text, read and replaced
//! whole, so a client can copy it from one daemon to another. The revision,
//! lock, check, and write are the store's (`hooks_store.rs`).

use std::collections::BTreeSet;

use rho_protocol::{HooksFileGetResponse, HooksFileSetParams, HooksFileSetResponse, RpcError};

use super::hooks_store::{HooksStore, Replacement};
use rho_sessions::hooks::EditedHooks;

/// Answers `rho/hooks/file/get`.
pub(super) fn get(store: &HooksStore) -> Result<HooksFileGetResponse, RpcError> {
    let snapshot = store.snapshot(&store.user())?;
    let text = snapshot.text()?.map(str::to_owned);
    Ok(HooksFileGetResponse::new(
        snapshot.path,
        snapshot.revision,
        text,
    ))
}

/// Answers `rho/hooks/file/set`: writes the text, or deletes the file when
/// there is none, while the file is still at the params' revision.
pub(super) async fn set(
    store: &HooksStore,
    params: HooksFileSetParams,
) -> Result<HooksFileSetResponse, RpcError> {
    let replacement = match params.text {
        // A whole file names no hook it is about, so any wrong one may stay.
        Some(text) => Replacement::Edited(EditedHooks {
            text,
            written: BTreeSet::new(),
        }),
        None => Replacement::Delete,
    };
    let revision = store
        .edit(&store.user(), &params.revision, |_| Ok(replacement))
        .await?;
    Ok(HooksFileSetResponse::new(revision))
}
