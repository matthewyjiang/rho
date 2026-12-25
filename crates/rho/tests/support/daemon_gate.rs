//! A gate before a machine's bridge, which holds the dials of the machines
//! linked with it for as long as a test wants none to arrive.

use tokio::{
    io::AsyncWriteExt as _,
    net::{TcpListener, TcpStream},
    sync::watch,
    task::{JoinHandle, JoinSet},
};

use super::{
    devices::install_bridge_record,
    sessions::{Sandbox, DEADLINE},
};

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
