//! What a call on a linked machine sees as the two machines switch from one
//! connection to another: both dialed, and they keep the one the machine
//! with the lower id opened, though the other came up first and carries a
//! call. A [`Gate`] before each bridge has the dials arrive in that order.

use std::path::Path;

use rho_protocol::{
    methods::{DeleteWork, MeshLink, MeshLinkCode, MeshList, SessionDelete, SessionDeleteParams},
    Client, ClientError, ErrorCode, LinkOpener, LinkState, MeshLinkCodeParams, MeshLinkParams,
    MeshListParams, SessionId,
};
use serde_json::{json, Value};
use tokio::{
    io::AsyncWriteExt as _,
    net::{TcpListener, TcpStream},
    sync::watch,
    task::{JoinHandle, JoinSet},
};

use super::{
    super::started,
    machine::{HeldWorktree, TOKEN},
    on_b, Outside,
};
use crate::{
    devices::{install_bridge_record, serve_bridge},
    mcp::{bash, Sandbox, BLOCKED},
};

const LOWER: &str = "1b4e28ba-2fa1-11d2-883f-0016d3cca427";
const HIGHER: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";

/// A loopback TCP relay to a bridge that holds each dial, which opens with a
/// `GET`, while it is shut; linking, which `POST`s, always passes. Stops
/// relaying when dropped.
pub(super) struct Gate {
    open: watch::Sender<bool>,
    /// How many dials wait at it.
    held: watch::Sender<usize>,
    accepting: JoinHandle<()>,
}

impl Gate {
    /// A shut gate before `sandbox`'s bridge, which listens on `upstream`,
    /// recorded as where other machines reach that bridge.
    pub(super) async fn before(sandbox: &Sandbox, upstream: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        install_bridge_record(sandbox, &format!("ws://{address}/ws"), upstream);
        let upstream = upstream.to_owned();
        let open = watch::Sender::new(false);
        let held = watch::Sender::new(0);
        let accepting = tokio::spawn({
            let (open, held) = (open.clone(), held.clone());
            async move {
                // Dropped with this task, which ends every connection.
                let mut connections = JoinSet::new();
                while let Ok((mut client, _)) = listener.accept().await {
                    let (mut opened, held) = (open.subscribe(), held.clone());
                    let upstream = upstream.clone();
                    connections.spawn(async move {
                        let mut first = [0];
                        if !matches!(client.peek(&mut first).await, Ok(1)) {
                            return;
                        }
                        if first == *b"G" {
                            held.send_modify(|held| *held += 1);
                            let open = opened.wait_for(|open| *open).await.is_ok();
                            held.send_modify(|held| *held -= 1);
                            if !open {
                                return;
                            }
                        }
                        let mut upstream = TcpStream::connect(upstream).await.unwrap();
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                        let _ = client.shutdown().await;
                    });
                }
            }
        });
        Self {
            open,
            held,
            accepting,
        }
    }

    pub(super) fn open(&self) {
        self.open.send_replace(true);
    }

    pub(super) fn shut(&self) {
        self.open.send_replace(false);
    }

    /// Waits until a dial waits at it.
    async fn holds_one(&self) {
        let mut held = self.held.subscribe();
        tokio::time::timeout(crate::mcp::DEADLINE, held.wait_for(|held| *held > 0))
            .await
            .expect("a dial reaches the gate")
            .unwrap();
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}

/// A machine with a bridge behind a [`Gate`], where the other dials it.
struct Machine {
    sandbox: Sandbox,
    client: Client,
    gate: Gate,
    _bridge: tokio::process::Child,
}

impl Machine {
    /// The machine called `name`, whose daemon has the id `id`.
    async fn start(name: &str, id: &str) -> Self {
        let sandbox = Sandbox::new();
        sandbox.set_permission_mode("bypass");
        write_identity(&sandbox.isolated.rho_home(), name, id);
        let client = sandbox.start_titling_daemon("tool-call").await;
        let (bridge, listening) = serve_bridge(&sandbox).await;
        let gate = Gate::before(&sandbox, &listening).await;
        Self {
            sandbox,
            client,
            gate,
            _bridge: bridge,
        }
    }

    async fn restart(&mut self) {
        let stopped = tokio::process::Command::from(self.sandbox.rho("tool-call"))
            .args(["daemon", "stop"])
            .status()
            .await
            .unwrap();
        assert!(stopped.success(), "rho daemon stop");
        self.client = self.sandbox.start_titling_daemon("tool-call").await;
    }

    /// Waits until it lists the other machine online over a connection
    /// `opener` opened.
    async fn wait_for_link(&self, opener: LinkOpener) {
        self.sandbox
            .poll_until(&format!("a link {opener:?} opened"), async || {
                let [other] = self
                    .client
                    .request::<MeshList>(&MeshListParams::default())
                    .await
                    .unwrap()
                    .machines
                    .try_into()
                    .unwrap();
                (matches!(other.state, LinkState::Online { .. }) && other.opened_by == Some(opener))
                    .then_some(())
            })
            .await;
    }
}

/// Whether a client of `daemon` follows `session`, whose turn is under way:
/// what a delete that refuses both says, the client first.
pub(super) async fn followed(daemon: &Client, session: &SessionId) -> bool {
    let refused = daemon
        .request::<SessionDelete>(&SessionDeleteParams {
            session: session.clone(),
            unless_attached: true,
            work: DeleteWork::Refuse,
        })
        .await
        .unwrap_err();
    match refused {
        ClientError::Rpc { error, .. } if error.code == ErrorCode::SessionInUse as i64 => true,
        ClientError::Rpc { error, .. } if error.code == ErrorCode::SessionBusy as i64 => false,
        refused => panic!("{refused}"),
    }
}

/// Gives the daemon of `rho_home`, not started yet, the identity `id`,
/// called `name`.
fn write_identity(rho_home: &Path, name: &str, id: &str) {
    use std::os::unix::fs::DirBuilderExt as _;

    let state_dir = rho_home.join("daemon");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&state_dir)
        .unwrap();
    std::fs::write(
        state_dir.join("identity.json"),
        json!({"id": id, "name": name}).to_string(),
    )
    .unwrap();
}

/// Which machine's connection comes up first, `a`'s or `b`'s, and when.
#[derive(Clone, Copy, Debug)]
enum First {
    /// `a`'s, as the two link.
    A,
    /// `b`'s, as the two link.
    B,
    /// `b`'s, as its daemon starts again.
    RestartedB,
}

/// What `a`'s outside agent got of what it asked of `b` over the first
/// connection, answered after the switch.
#[derive(Debug)]
struct Answers {
    new: Result<Value, String>,
    wait: Result<Value, String>,
}

/// Has `a`'s outside agent wait on a session on `b` and start another over
/// the connection `first` says, and the two machines switch to the other's
/// while `b` opens the one and the other's turn still runs.
async fn asks_across_a_switch(first: First) -> Answers {
    let (a_id, b_id) = match first {
        First::A => (HIGHER, LOWER),
        First::B | First::RestartedB => (LOWER, HIGHER),
    };
    let b = Machine::start("b", b_id).await;
    let a = Machine::start("a", a_id).await;
    rho_providers::ensure_rustls_ring_provider();
    let code = b
        .client
        .request::<MeshLinkCode>(&MeshLinkCodeParams::default())
        .await
        .unwrap()
        .pairing;
    a.client
        .request::<MeshLink>(&MeshLinkParams::new(code))
        .await
        .unwrap();
    let (a, b) = if matches!(first, First::RestartedB) {
        a.gate.open();
        b.gate.open();
        a.wait_for_link(LinkOpener::ThisMachine).await;
        a.gate.shut();
        b.gate.shut();
        let mut b = b;
        b.restart().await;
        (a, b)
    } else {
        (a, b)
    };

    let (dials_first, dials_second, first_on_a, second_on_a) = match first {
        First::A => (&a, &b, LinkOpener::ThisMachine, LinkOpener::Peer),
        First::B | First::RestartedB => (&b, &a, LinkOpener::Peer, LinkOpener::ThisMachine),
    };
    // Dialing already, so it goes on though the first comes up meanwhile.
    dials_first.gate.holds_one().await;
    dials_second.gate.open();
    a.wait_for_link(first_on_a).await;

    let outside = Outside::serve(&a.sandbox, TOKEN).await;
    let worktree = HeldWorktree::of(&b.sandbox);
    let running = started(
        &crate::mcp::call(
            &outside.client,
            "new",
            json!({"machine": "b", "workspace": worktree.workspace, "prompt": bash(BLOCKED)}),
        )
        .await,
    );
    assert!(!followed(&b.client, &on_b(&running)).await);
    let (new, wait, ()) = tokio::join!(
        crate::mcp::call(
            &outside.client,
            "new",
            json!({
                "machine": "b",
                "workspace": worktree.workspace,
                "prompt": "hello",
                "worktree": true,
            }),
        ),
        crate::mcp::call(
            &outside.client,
            "wait",
            json!({"session": running, "timeout_secs": 50}),
        ),
        async {
            worktree.asked(&a.sandbox).await;
            b.sandbox
                .poll_until("the wait to follow the session", async || {
                    followed(&b.client, &on_b(&running)).await.then_some(())
                })
                .await;
            dials_first.gate.open();
            a.wait_for_link(second_on_a).await;
            worktree.release();
            std::fs::write(worktree.workspace.join("go"), "").unwrap();
        }
    );
    Answers { new, wait }
}

// Covers: what an agent asked of a linked machine is answered though the two
// machines switch to another connection meanwhile: a session it starts,
// instead of leaving unknown whether it opened, and a `wait` on one. It holds
// whichever of them asked on the connection given up, and also as they
// connect again after one's daemon restarted.
// Owner: daemon mesh link supervisor, through session control, two linked
// daemons and their bridges.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_and_a_wait_are_answered_across_a_switch_of_connections() {
    let mut answers = Vec::new();
    for first in [First::A, First::B, First::RestartedB] {
        answers.push((first, asks_across_a_switch(first).await));
    }
    assert!(
        answers.iter().all(|(_, Answers { new, wait })| {
            new.as_ref().is_ok_and(|new| new["session"].is_string())
                && wait.as_ref().is_ok_and(|wait| wait["done"] == json!(true))
        }),
        "by whose connection came first: {answers:#?}"
    );
}
