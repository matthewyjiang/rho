#![cfg_attr(test, recursion_limit = "256")]

//! Pull requests the daemon links to sessions and watches for them.
//!
//! - [`model`]: what a PR is, and what one batched read asks and answers.
//! - [`gh_query`]: the GraphQL query for a read, and its parser.
//! - [`forge`]: the provider interface for reads and machine operations.
//! - [`provider`]: machine operations using the login captured by the host.
//! - [`gh`]: `GhCli`, which runs `gh` for GitHub.
//! - [`adapter`]: programs that connect other forges, run as another one.
//! - [`registry`]: [`ForgeRegistry`], which forge serves a host.
//! - [`target`]: which pull request a text names.
//! - [`watch`]: the pure evaluator of one watch against one read.
//! - [`patch`]: what a pull request changes, as a patch cut to a limit.
//! - [`news`]: news as the model reads it and as clients show it.
//! - [`record`]: what the daemon keeps for one session: links, watches, news.
//! - [`store`]: the per-session record files, replaced atomically.
//! - [`service`]: [`PullRequests`], the daemon-wide service.
//! - [`checkout`]: what a session's workspace has checked out.
//! - [`interest`]: the leases clients take on what they list and show.
//! - [`due`]: what a poll pass reads, from the state and the leases.
//! - [`poller`]: one poll pass, the reads a show or a watch makes itself.
//! - [`line`]: who waits for a host, and the task that reads it in batches.
//! - [`reader`]: the one door to the forges, a host at a time.
//! - [`reads`]: what reads of the forge learned, and how it is kept.
//! - [`inbox`]: [`PullRequestInbox`], one session's side of the service.
//! - [`shared_read`]: a pull request as text for a model.
//! - [`wire`]: a session's pull requests as `rho-protocol` sends them.
//!
//! Branch lookups and the parts of [`model::PrDetail`] no watch reads serve
//! clients, which list and show a session's pull requests.

// The daemon resolves each session's checkout as a client asks.
pub mod adapter;
pub mod checkout;
mod cli_forge;
mod due;
mod forge;
mod forges;
mod gh;
mod gh_query;
mod gitlab;
mod inbox;
mod interest;
mod line;
mod model;
mod news;
mod patch;
mod poller;
pub mod provider;
mod reader;
mod reads;
mod record;
mod registry;
mod service;
mod shared_read;
mod state;
mod store;
mod target;
#[cfg(any(test, feature = "test-support"))]
mod test_forge;
mod watch;
mod wire;

// The surface the daemon's wiring and the PR tools consume.
use self::{
    forge::MachineForge,
    gh::{holds_sign_in, is_http_refusal, login_shell_finds, quiet_gh, GhCli, Sought},
    patch::{quoted, Cutter},
    registry::{no_forge, Served},
};
pub use self::{
    forge::{ForgeListing, ForgeLogin},
    forges::{AdapterConfig, ForgeConfig, ForgeHost, ForgeProgram, ForgesConfig},
    gh::{gh_failure, GH_ACTIONS, GH_TOKEN_DEADLINE},
    inbox::{
        CheckCounts, LastRead, Linked, ListedPullRequest, NewsBatch, PullRequestError,
        PullRequestInbox, Unlinked, Unwatched, Watched,
    },
    interest::LISTED_LEASE,
    model::{Mergeable, PrId, PrState, Rollup, GITHUB},
    news::section,
    patch::{Changes, Cut},
    poller::{LINKED_POLL, WATCH_POLL},
    record::{LinkOrigin, NEWS_PER_SESSION},
    registry::{ForgeRegistry, ReadForges},
    service::{PullRequests, ShowRead, ShowTarget, Standing},
    state::{Gate, News},
    target::adapter_url as url_on_adapter,
};
#[cfg(any(test, feature = "test-support"))]
pub use self::{
    model::{BranchId, Head, RepoId},
    test_forge::ScriptedForge,
    watch::READ_FAILURE_LIMIT,
};
