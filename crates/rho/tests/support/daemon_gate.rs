//! A gate before a machine's bridge, which holds the dials of the machines
//! linked with it for as long as a test wants none to arrive.

use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{
        tcp::{OwnedReadHalf, OwnedWriteHalf},
        TcpListener, TcpStream,
    },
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
    /// it listens, and the gate. One that `hides` a daemon feature has the
    /// machine's hello not name it, as an earlier rho's doesn't.
    pub(super) async fn serve_bridge(
        sandbox: &Sandbox,
        hides: Option<&'static str>,
    ) -> (Bridge, HeldAddress, Self) {
        let listening = HeldAddress::claim();
        let gate = Self::before(&listening, hides).await;
        let bridge = Bridge::serve_behind(sandbox, &listening, &gate.address).await;
        (bridge, listening, gate)
    }

    /// A shut gate before the bridge that listens on `upstream`.
    async fn before(upstream: &str, hides: Option<&'static str>) -> Self {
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
                        let Some(feature) = hides else {
                            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                            let _ = client.shutdown().await;
                            return;
                        };
                        let (mut asks, hears) = client.into_split();
                        let (answers, mut asked) = upstream.into_split();
                        let asking = async {
                            let _ = tokio::io::copy(&mut asks, &mut asked).await;
                            let _ = asked.shutdown().await;
                        };
                        tokio::join!(asking, copy_hiding(answers, hears, feature));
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

/// Copies what a bridge `answers`, which it sends as plain JSON, renaming
/// `feature` to one of the same length no rho knows.
async fn copy_hiding(mut answers: OwnedReadHalf, mut hears: OwnedWriteHalf, feature: &str) {
    let named = format!("\"{feature}\"").into_bytes();
    let hidden = format!("\"{}\"", "x".repeat(feature.len())).into_bytes();
    let mut held = Vec::new();
    while let Ok(1..) = answers.read_buf(&mut held).await {
        while let Some(at) = held.windows(named.len()).position(|bytes| bytes == named) {
            held.splice(at..at + named.len(), hidden.iter().copied());
        }
        // A name a read cut short waits for its rest.
        let cut = (1..named.len())
            .rev()
            .find(|cut| held.ends_with(&named[..*cut]))
            .unwrap_or(0);
        let rest = held.split_off(held.len() - cut);
        if hears.write_all(&held).await.is_err() {
            return;
        }
        held = rest;
    }
    let _ = hears.write_all(&held).await;
    let _ = hears.shutdown().await;
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.accepting.abort();
    }
}
