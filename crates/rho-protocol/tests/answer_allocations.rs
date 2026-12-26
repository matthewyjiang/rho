//! What a long answer costs the allocator, end to end. In a binary of its
//! own, for its allocator.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    future::pending,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use rho_protocol::{
    methods::JobList, serve_connection, BuildId, Client, ClientHello, ClientInfo, DaemonInfo,
    DaemonStatus, JobListParams, JobListResponse, JobSummary, ProtocolVersion, RestartCost,
    Service, SettingsService,
};

/// The system's allocator, counting the blocks it hands out.
struct Counting;

static BLOCKS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes to `System` as it came.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        BLOCKS.fetch_add(1, Ordering::Relaxed);
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        System.dealloc(block, layout);
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        System.realloc(block, layout, size)
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

const JOBS: usize = 2_000;

/// Answers the job list, which it copies as the daemon builds its own.
struct Jobs(Vec<JobSummary>);

impl Service for Jobs {
    async fn status(&self) -> DaemonStatus {
        unreachable!("nobody asks for the status")
    }

    async fn stop(&self) {}

    async fn restart(&self) {}

    async fn list_jobs(&self) -> JobListResponse {
        JobListResponse {
            jobs: self.0.clone(),
        }
    }

    fn refused_newer(&self, _: ProtocolVersion) -> RestartCost {
        unreachable!("the client speaks this version")
    }

    fn skewed(&self, _: &ClientInfo, _: &BuildId) -> RestartCost {
        unreachable!("both are of one build")
    }
}

impl SettingsService for Jobs {}

// Covers: a list goes to a client and into its type without a block for each
// of its values on the way, on either side. On a daemon that lists thousands
// of jobs many times a minute those blocks were most of its page faults.
// Owner: protocol answers.
#[tokio::test]
async fn a_long_list_is_not_built_value_by_value() {
    let job = |n: usize| -> JobSummary {
        serde_json::from_value(serde_json::json!({
            "id": format!("job-{n:036}"), "kind": "session", "state": "idle",
            "workspace": format!("/work/project-{n}"), "session": format!("{n:036}"),
            "created_at": n, "updated_at": n, "result_pending": false,
            "title": format!("What job {n} is about"),
            "agent": "worker",
            "live": {
                "title": format!("What job {n} is about"),
                "model": {"provider": "local", "model": "m"},
            },
        }))
        .unwrap()
    };
    let jobs: Vec<_> = (0..JOBS).map(job).collect();
    let (client, server) = tokio::io::duplex(1 << 20);
    let service = Arc::new(Jobs(jobs.clone()));
    tokio::spawn(async move {
        let info = DaemonInfo {
            version: "test".into(),
            pid: 1,
            build: BuildId::of_this_crate(),
        };
        serve_connection(server, &info, service, pending()).await
    });
    let hello = ClientHello::frontend(ClientInfo {
        name: "test".into(),
        version: "0".into(),
    });
    let (client, _notifications, _) = Client::handshake(client, hello).await.unwrap();

    let blocks = || BLOCKS.load(Ordering::Relaxed);
    let before = blocks();
    let copies = [jobs.clone(), jobs.clone()];
    let copied = blocks() - before;
    let before = blocks();
    let answer = client.request::<JobList>(&JobListParams {}).await.unwrap();
    let asked = blocks() - before;

    assert!(answer.jobs == copies[0], "the list changed on its way");
    // The daemon's copy and the client's, and little beside them.
    assert!(
        asked < copied + JOBS,
        "{asked} blocks for {JOBS} jobs, of which two copies take {copied}"
    );
}
