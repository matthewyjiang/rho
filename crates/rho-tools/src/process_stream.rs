//! Capture primitives shared by the shell tools that stream child output.

use std::time::Duration;

use tokio::io::AsyncReadExt as _;

use crate::cancellation::RunCancellation;

/// How long what a command started may go on writing once the command ended.
pub(crate) const FINAL_OUTPUT_GRACE: Duration = Duration::from_millis(250);

/// Identifies which child pipe a captured chunk came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamKind {
    Stdout,
    Stderr,
}

impl StreamKind {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }
}

/// Last bytes of one child stream that fell past the retained output budget.
///
/// The capture keeps the start of the output. Readers also need its end,
/// where errors usually are, so this keeps the last `limit` dropped bytes.
/// `lost` counts those gone between the retained start and this tail.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StreamTail {
    /// Up to twice `limit`, so that a push seldom moves the kept bytes.
    recent: Vec<u8>,
    limit: usize,
    pushed: usize,
}

impl StreamTail {
    /// Keeps the last `limit` bytes pushed.
    pub fn new(limit: usize) -> Self {
        Self {
            recent: Vec::new(),
            limit,
            pushed: 0,
        }
    }

    /// Adds bytes that followed the retained start.
    pub fn push(&mut self, dropped: &[u8]) {
        self.pushed += dropped.len();
        self.recent.extend_from_slice(dropped);
        if self.recent.len() > self.limit.saturating_mul(2) {
            self.recent.drain(..self.recent.len() - self.limit);
        }
    }

    /// The bytes kept.
    pub fn bytes(&self) -> &[u8] {
        &self.recent[self.recent.len().saturating_sub(self.limit)..]
    }

    pub(crate) fn lost(&self) -> usize {
        self.pushed.saturating_sub(self.limit)
    }
}

/// Note appended to captured stderr when reading a child pipe fails, so a
/// truncated capture is never reported as the command's complete output.
pub(crate) fn capture_failure_notice(kind: StreamKind, error: &std::io::Error) -> String {
    format!("\n[rho: {} capture ended early: {error}]\n", kind.label())
}

/// Reads `pipe` to its end, or, from `last_read` on, what it holds by then.
pub(crate) async fn read_pipe<P: ChildPipe>(
    kind: StreamKind,
    pipe: P,
    chunk_tx: tokio::sync::mpsc::Sender<(StreamKind, Vec<u8>)>,
    last_read: RunCancellation,
) {
    let Some(open) = read_stream(kind, pipe, chunk_tx.clone(), last_read).await else {
        return;
    };
    let last = match open.held().await {
        Ok(bytes) => (kind, bytes),
        Err(error) => (
            StreamKind::Stderr,
            capture_failure_notice(kind, &error).into_bytes(),
        ),
    };
    let _ = chunk_tx.send(last).await;
}

/// A child's output pipe. [`Self::held`] returns what lies in it without
/// waiting for its end, which a process that left the tree can hold back.
pub(crate) trait ChildPipe: tokio::io::AsyncRead + Send + Unpin + 'static {
    fn held(self) -> impl std::future::Future<Output = std::io::Result<Vec<u8>>> + Send;
}

#[cfg(unix)]
impl ChildPipe for tokio::process::ChildStdout {
    async fn held(self) -> std::io::Result<Vec<u8>> {
        held_in(self.into_owned_fd()?)
    }
}

#[cfg(unix)]
impl ChildPipe for tokio::process::ChildStderr {
    async fn held(self) -> std::io::Result<Vec<u8>> {
        held_in(self.into_owned_fd()?)
    }
}

/// Asks the kernel, not the runtime, which may not have heard of it yet. Only
/// as much as `pipe` holds now, as its writer may never stop.
#[cfg(unix)]
fn held_in(pipe: std::os::fd::OwnedFd) -> std::io::Result<Vec<u8>> {
    use std::{io::Read as _, os::fd::AsRawFd as _};
    let mut held: libc::c_int = 0;
    // SAFETY: `pipe` is open, and FIONREAD writes one int.
    if unsafe { libc::ioctl(pipe.as_raw_fd(), libc::FIONREAD, &mut held) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    let mut bytes = Vec::new();
    std::fs::File::from(pipe)
        .take(u64::try_from(held).unwrap_or(0))
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// A read may be under way on a thread of its own here, so the pipe can't be
/// asked. Reads until one waits, or a pipe's 64 KiB are through.
#[cfg(windows)]
impl<P: tokio::io::AsyncRead + Send + Unpin + 'static> ChildPipe for P {
    async fn held(mut self) -> std::io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut buffer = [0; 8192];
        for _ in 0..=8 {
            match tokio::time::timeout(FINAL_OUTPUT_GRACE, self.read(&mut buffer)).await {
                Ok(Ok(0)) | Err(_) => break,
                Ok(read) => bytes.extend_from_slice(&buffer[..read?]),
            }
        }
        Ok(bytes)
    }
}

/// Sends what `reader` yields until it ends or fails. Returns it still open
/// at `last_read`.
pub(crate) async fn read_stream<R>(
    kind: StreamKind,
    mut reader: R,
    chunk_tx: tokio::sync::mpsc::Sender<(StreamKind, Vec<u8>)>,
    last_read: RunCancellation,
) -> Option<R>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut buffer = [0; 8192];
    loop {
        let read = tokio::select! {
            biased;
            () = last_read.cancelled() => return Some(reader),
            read = reader.read(&mut buffer) => read,
        };
        match read {
            Ok(0) => break,
            Err(error) => {
                // Report the truncation instead of returning a silently short
                // capture that reads like complete command output.
                let _ = chunk_tx
                    .send((
                        StreamKind::Stderr,
                        capture_failure_notice(kind, &error).into_bytes(),
                    ))
                    .await;
                break;
            }
            Ok(n) => {
                // Stop once the consumer is gone so escaped writers cannot keep
                // these tasks allocating and discarding output forever.
                if chunk_tx.send((kind, buffer[..n].to_vec())).await.is_err() {
                    break;
                }
            }
        }
    }
    None
}
