//! `rho/session/search` over the socket: the sessions `rho/session/list`
//! lists whose conversation holds every word of a query, from the session
//! store's search index, the one the agent's `sessions` tool searches
//! (`session::search_index`).
//!
//! A search waits a moment for the index to take in what changed
//! ([`search_refresh`]). While the index lacks transcripts, as on a daemon's
//! first search, or that takes longer, it answers from what the index holds
//! with `indexing` set.

use std::num::{NonZeroU32, NonZeroUsize};

use rho_protocol::{
    ErrorCode, RpcError, SessionSearchHit, SessionSearchParams, SessionSearchResponse,
};

use super::{catalog::summary_to_wire, Sessions};
use rho_sessions::{
    app::row_locations,
    session::{
        catalog,
        search_page::{self, SearchError, SearchRequest},
        search_refresh,
    },
};

/// Sessions per page unless a client asks for another size. A hit with two
/// excerpts of ~320 characters is under a kilobyte, so a page is ~15 KB.
const DEFAULT_PAGE_SIZE: NonZeroUsize = NonZeroUsize::new(20).unwrap();

/// The most sessions one page holds: what a client shows at once, ~75 KB.
/// A client that wants more follows `next_cursor`.
const MAX_PAGE_SIZE: usize = 100;

impl Sessions {
    /// One page of the listed sessions whose conversation matches
    /// `params.query`, newest first.
    pub(in crate::app::daemon_host) async fn search(
        &self,
        params: SessionSearchParams,
    ) -> Result<SessionSearchResponse, RpcError> {
        let limit = page_size(params.limit)?;
        let request = search_page::check(SearchRequest {
            query: &params.query,
            cwd: params.cwd.as_deref(),
            cursor: params.cursor.as_deref(),
            limit,
        })
        .map_err(refused)?;
        let root = rho_sessions::session::session_root_in(&self.rho_home);
        let stopping = self.stopping.clone();
        let jobs = self.jobs.clone();
        let searched = tokio::task::spawn_blocking(move || {
            // Listing fills a new session index, which journals its
            // transcripts for the refresh below to read.
            let listed =
                search_page::listed(&root, params.cwd.as_deref(), &jobs.pruned_worktrees())?;
            let (connection, refresh) = search_refresh::up_to_date(
                &root,
                /*reconcile*/ false,
                row_locations,
                &stopping,
            )
            .map_err(SearchError::Store)?;
            let page =
                search_page::search(&connection, listed, request).map_err(|error| match error {
                    SearchError::Store(error) => {
                        SearchError::Store(search_refresh::why_ended(error))
                    }
                    refused => refused,
                })?;
            Ok::<_, SearchError>((page, refresh.indexing || refresh.may_miss_recent))
        })
        .await
        .map_err(|error| failed(&error.into()))?;
        let (page, indexing) = searched.map_err(refused)?;
        catalog::reconcile_behind();
        let seen = self.listing_of(page.hits.iter().map(|hit| hit.summary.id.as_str()));
        Ok(SessionSearchResponse::new(
            page.hits
                .into_iter()
                .zip(seen)
                .map(|(hit, seen)| {
                    SessionSearchHit::new(
                        summary_to_wire(hit.summary, seen),
                        hit.matching_messages,
                        hit.excerpts,
                    )
                })
                .collect(),
            page.next_cursor,
            page.total,
            indexing,
        ))
    }
}

/// `limit` as a page size: [`DEFAULT_PAGE_SIZE`] when absent, and refused
/// over [`MAX_PAGE_SIZE`].
fn page_size(limit: Option<NonZeroU32>) -> Result<NonZeroUsize, RpcError> {
    let Some(limit) = limit else {
        return Ok(DEFAULT_PAGE_SIZE);
    };
    NonZeroUsize::try_from(limit)
        .ok()
        .filter(|size| size.get() <= MAX_PAGE_SIZE)
        .ok_or_else(|| {
            RpcError::new(
                ErrorCode::InvalidParams,
                format!(
                    "limit {limit} is over the session search's page limit (MAX_PAGE_SIZE = {MAX_PAGE_SIZE})"
                ),
            )
        })
}

/// The error a search answers for `error`: the request's own mistakes are
/// `InvalidParams`, the store's failures `InternalError`.
fn refused(error: SearchError) -> RpcError {
    match error {
        SearchError::BlankQuery
        | SearchError::LongQuery(_)
        | SearchError::RelativeCwd
        | SearchError::UnknownCursor(_) => {
            RpcError::new(ErrorCode::InvalidParams, error.to_string())
        }
        SearchError::Store(error) => failed(&error),
    }
}

fn failed(error: &anyhow::Error) -> RpcError {
    RpcError::new(
        ErrorCode::InternalError,
        format!("could not search the sessions: {error:#}"),
    )
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
