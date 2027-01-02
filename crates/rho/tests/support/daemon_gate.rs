//! A gate before a machine's bridge, which holds the dials of the machines
//! linked with it for as long as a test wants none to arrive.

use tokio::{
    io::AsyncWriteExt as _,
    net::{TcpListener, TcpStream},
    sync::watch,
    task::{JoinHandle, JoinSet},
};

use super::{
    network::Bridge,
    serve_http::HeldAddress,
    sessions::{Sandbox, DEADLINE},
};

/// A loopback TCP relay to a bridge that holds each dial, which opens with a
/// `GET`, while it is shut; linking, which `POST`s, always passes. Stops
/// relaying when dropped.
pub(super) struct Gate {
    /// Where the other machines reach the bridge through it.
    pub(super) address: String,
    open: watch::Sender<bool>,
    /// How many dials wait at it.
    held: watch::Sender<usize>,
    accepting: JoinHandle<()>,
}

impl Gate {
    /// Has `sandbox`'s running daemon serve a bridge behind a shut gate,
    /// which is recorded as where other machines reach it: the bridge, where
    /// it listens, and the gate.
    pub(super) async fn serve_bridge(sandbox: &Sandbox) -> (Bridge, HeldAddress, Self) {
        let listening = HeldAddress::claim();
        let gate = Self::before(&listening).await;
        let bridge = Bridge::serve_behind(sandbox, &listening, &gate.address).await;
        (bridge, listening, gate)
    }

    /// A shut gate before the bridge that listens on `upstream`.
    async fn before(upstream: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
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
            address,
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
    pub(super) async fn holds_one(&self) {
        let mut held = self.held.subscribe();
        tokio::time::timeout(DEADLINE, held.wait_for(|held| *held > 0))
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
