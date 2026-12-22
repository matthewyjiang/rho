use std::{path::Path, sync::Arc};

use pretty_assertions::assert_eq;
use rho_sdk::SessionId;
use tempfile::TempDir;

use super::ForgeRegistry;
use crate::{
    app::pull_requests::{
        checkout::{resolve, Worktree},
        model::{BranchId, PrState, RepoId},
        record::LinkOrigin,
        service::PullRequests,
        test_forge::ScriptedForge,
    },
    git::test_git::git,
};

/// In unix milliseconds.
const NOW: u64 = 1_700_000_000_000;
/// A host with an entry of its own, besides github.com.
const REGISTERED: &str = "forge.example";
const UNREGISTERED: &str = "ghe.example";

/// Which forge a host's reads went through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Through {
    Gh,
    /// The entry of [`REGISTERED`].
    Entry,
}

/// A service over two forges: `gh`, and `entry` for [`REGISTERED`].
struct Fixture {
    dir: TempDir,
    gh: Arc<ScriptedForge>,
    entry: Arc<ScriptedForge>,
    service: PullRequests,
}

impl Fixture {
    /// Its workspace is on branch `feature`, with `origin` at `url`.
    fn with_origin(url: &str) -> Self {
        let dir = TempDir::new().unwrap();
        git(dir.path(), &["init", "--quiet", "--initial-branch=feature"]);
        git(dir.path(), &["remote", "add", "origin", url]);
        let (gh, entry) = (ScriptedForge::new(), ScriptedForge::new());
        let forges = ForgeRegistry::built_in(gh.clone()).with(REGISTERED, entry.clone());
        let service = PullRequests::open(&dir.path().join("state"), forges);
        Self {
            dir,
            gh,
            entry,
            service,
        }
    }

    fn workspace(&self) -> &Path {
        self.dir.path()
    }

    /// The branches asked for since the last call, and through which forge.
    fn branches_asked(&self) -> Vec<(Through, BranchId)> {
        [(Through::Gh, &self.gh), (Through::Entry, &self.entry)]
            .into_iter()
            .flat_map(|(through, forge)| {
                let plans = forge.take_asked();
                let branches = plans.into_iter().flat_map(|plan| plan.branches);
                branches.map(move |branch| (through, branch))
            })
            .collect()
    }
}

// Covers: a listed session's branch is looked up through the forge
// registered for its origin's host, and not at all on a host without one,
// which would send that host the user's sign-in.
// Owner: PR service
#[tokio::test]
async fn a_branch_is_looked_up_through_its_hosts_entry() {
    let cases = [
        ("github.com", "github.com", Some(Through::Gh)),
        ("Forge.Example", REGISTERED, Some(Through::Entry)),
        (UNREGISTERED, UNREGISTERED, None),
    ];
    for (written, host, through) in cases {
        let fixture = Fixture::with_origin(&format!("https://{written}/acme/widgets.git"));
        let forges = fixture.service.forges();
        let checkout = resolve(forges, fixture.workspace(), Worktree::Shared).await;

        fixture.service.list(&SessionId::new(), checkout, NOW);
        fixture.service.tick(NOW).await;

        let branch = BranchId {
            repo: RepoId {
                host: host.to_owned(),
                owner: "acme".to_owned(),
                name: "widgets".to_owned(),
            },
            branch: "feature".to_owned(),
        };
        let expected: Vec<_> = through
            .map(|through| (through, branch))
            .into_iter()
            .collect();
        assert_eq!(fixture.branches_asked(), expected, "origin on {written}");
    }
}

// Covers: a linked pull request is read through its host's entry whatever
// the workspace's origin, and one on an origin host without an entry is
// still linked and read through gh, as on GitHub Enterprise.
// Owner: PR service
#[tokio::test]
async fn a_linked_pull_request_is_read_through_its_hosts_forge() {
    let cases = [(REGISTERED, Through::Entry), (UNREGISTERED, Through::Gh)];
    for (host, through) in cases {
        let fixture = Fixture::with_origin(&format!("git@{UNREGISTERED}:acme/widgets.git"));
        let url = format!("https://{host}/acme/widgets/pull/12");
        // Only the expected forge has it, so only its answer reads.
        match through {
            Through::Gh => fixture.gh.set_open(&url, &[], &[]),
            Through::Entry => fixture.entry.set_open(&url, &[], &[]),
        }
        let inbox = fixture
            .service
            .inbox(&SessionId::new(), fixture.workspace());

        inbox.link(&url, LinkOrigin::Agent, NOW).await.unwrap();
        fixture.service.tick(NOW).await;

        let read: Vec<_> = inbox
            .list(NOW)
            .into_iter()
            .map(|listed| (listed.url, listed.last_read.map(|read| read.state)))
            .collect();
        assert_eq!(read, [(url, Some(PrState::Open))], "on {host}");
    }
}
