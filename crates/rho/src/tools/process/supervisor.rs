use super::{
    handover::{SilenceNotice, SilenceWatch},
    record::{RetainedChunk, SharedRecord},
    types::{Chunk, ProcessLimits, State, Stream},
};
use rho_other_agents::cli_runtime::child_termination::ProcessTree;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    sync::mpsc,
};

/// How long the output of a process rho ended may take to end after the process: as
/// long as the process itself had.
const DRAIN_GRACE: Duration = super::STOP_GRACE;

/// Why the output of a process rho ended may go on without being read.
const OUTPUT_LEFT_OPEN: &str = "stopped reading its output, which was still open: something it started may have left its process group and still run";

/// Forwards `r`'s output in reads, each cut where its UTF-8 is whole: a
/// sequence a read splits waits for the rest, so the chunk text holds the
/// bytes the process wrote. What is left at the end goes as it is.
pub(super) async fn reader<R: AsyncRead + Unpin>(
    stream: Stream,
    mut r: R,
    tx: mpsc::Sender<(Stream, Vec<u8>)>,
) {
    let mut b = [0; 8192];
    let mut characters = WholeCharacters::default();
    while let Ok(n) = r.read(&mut b).await {
        if n == 0 {
            break;
        }
        let bytes = characters.whole(&b[..n]);
        if !bytes.is_empty() && tx.send((stream, bytes)).await.is_err() {
            return;
        }
    }
    let rest = characters.rest();
    if !rest.is_empty() {
        let _ = tx.send((stream, rest)).await;
    }
}

/// Keeps back a character the end of a read cuts in two until the next.
#[derive(Default)]
pub(super) struct WholeCharacters(Vec<u8>);

impl WholeCharacters {
    /// `read` after what was kept back, up to its last whole character.
    pub(super) fn whole(&mut self, read: &[u8]) -> Vec<u8> {
        let Self(pending) = self;
        pending.extend_from_slice(read);
        let tail = pending.split_off(whole_utf8_len(pending));
        std::mem::replace(pending, tail)
    }

    /// What is left once the stream ended.
    pub(super) fn rest(self) -> Vec<u8> {
        let Self(pending) = self;
        pending
    }
}

/// The length of `bytes` without a UTF-8 sequence that its end cuts short.
/// Bytes that can never be UTF-8 count as whole: they decode lossily now,
/// as they would later.
fn whole_utf8_len(bytes: &[u8]) -> usize {
    let mut whole = 0;
    loop {
        match std::str::from_utf8(&bytes[whole..]) {
            Ok(_) => return bytes.len(),
            Err(error) => match error.error_len() {
                Some(invalid) => whole += error.valid_up_to() + invalid,
                // A valid prefix the end cuts off.
                None => return whole + error.valid_up_to(),
            },
        }
    }
}
#[expect(
    clippy::too_many_arguments,
    reason = "supervisor owns the child and its distinct output and control channels"
)]
pub(super) async fn supervise(
    rec: SharedRecord,
    mut child: tokio::process::Child,
    mut rx: mpsc::Receiver<(Stream, Vec<u8>)>,
    mut stop: mpsc::UnboundedReceiver<Duration>,
    timeout: Option<Duration>,
    limits: ProcessLimits,
    tree: Arc<ProcessTree>,
    exited: Arc<tokio::sync::Notify>,
) {
    // The agent didn't choose to run it here, and its call wouldn't have
    // waited for output that something it started keeps open either.
    let handed_over = rec.lock().unwrap().silence != SilenceNotice::Off;
    let mut silence = SilenceWatch::new(rec.clone());
    let mut final_state = State::Exited;
    // When to stop reading output that doesn't end, once rho ended it.
    let mut give_up: Option<tokio::time::Instant> = None;
    // A `pending` deadline makes the timeout arm inert when no timeout is set,
    // so both modes share one select loop.
    let deadline = async {
        match timeout {
            Some(timeout) => tokio::time::sleep(timeout).await,
            None => std::future::pending::<()>().await,
        }
    };
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            Some((stream, bytes)) = rx.recv() => {
                push(&rec, stream, bytes, &limits);
                silence.restart();
            }
            () = silence.passed() => silence.tell(&exited),
            grace = stop.recv() => {
                // An exit the stop came too late for is told as it was.
                if let Ok(Some(status)) = child.try_wait() {
                    record_exit(&rec, Ok(status));
                    tree.kill();
                } else {
                    final_state = State::Terminated;
                    let status = tree.terminate(&mut child, grace.unwrap_or_default()).await;
                    record_exit(&rec, status);
                }
                give_up = Some(tokio::time::Instant::now() + DRAIN_GRACE);
                break;
            }
            _ = &mut deadline => {
                final_state = State::TimedOut;
                let _ = tree.terminate(&mut child, Duration::ZERO).await;
                give_up = Some(tokio::time::Instant::now() + DRAIN_GRACE);
                break;
            }
            status = child.wait() => {
                record_exit(&rec, status);
                if handed_over {
                    give_up = Some(tokio::time::Instant::now() + DRAIN_GRACE);
                }
                // The leader can exit while descendants survive (`sleep
                // 300 & exit 0`). End the whole group so the drain below
                // always reaches EOF and no descendant outlives the
                // record, matching the exact-process adapter.
                tree.kill();
                break;
            }
        }
    }
    rec.lock().unwrap().exited_at = Some(Instant::now());
    // The process has ended, and so has its tree: only output is left. A
    // descendant that left the tree can hold the pipes open for good, so a
    // stop or the timeout, before or during this, bounds it. How the process
    // ended stays.
    loop {
        let given_up = async {
            match give_up {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            output = rx.recv() => {
                let Some((stream, bytes)) = output else { break };
                push(&rec, stream, bytes, &limits);
            }
            // Its grace was for the process, which has ended.
            Some(_) = stop.recv() => {
                give_up.get_or_insert_with(|| tokio::time::Instant::now() + DRAIN_GRACE);
            }
            // The time the agent gave it holds for its output too.
            () = &mut deadline, if give_up.is_none() => {
                give_up = Some(tokio::time::Instant::now() + DRAIN_GRACE);
            }
            () = given_up => {
                rec.lock().unwrap().detail = Some(OUTPUT_LEFT_OPEN.into());
                break;
            }
        }
    }
    let _delivery = crate::app::notification_delivery::lock();
    let mut r = rec.lock().unwrap();
    r.stop = None;
    r.tree = None;
    r.state = final_state;
    r.completed = Some(Instant::now());
    r.notify.notify_waiters();
    drop(r);
    exited.notify_waiters();
}
fn record_exit(rec: &SharedRecord, status: std::io::Result<std::process::ExitStatus>) {
    let Ok(status) = status else { return };
    let mut r = rec.lock().unwrap();
    r.exit_code = status.code();
    #[cfg(unix)]
    {
        r.signal = std::os::unix::process::ExitStatusExt::signal(&status);
    }
}
pub(super) fn push(rec: &SharedRecord, stream: Stream, b: Vec<u8>, limits: &ProcessLimits) {
    let mut r = rec.lock().unwrap();
    let len = b.len();
    let cursor = r.next;
    r.next += 1;
    r.bytes += len;
    r.chunks.push_back(RetainedChunk {
        chunk: Chunk {
            cursor,
            stream,
            text: String::from_utf8_lossy(&b).into_owned(),
        },
        byte_cost: len,
    });
    r.last_output_at = Some(Instant::now());
    while r.bytes > limits.max_bytes || r.chunks.len() > limits.max_chunks {
        if let Some(c) = r.chunks.pop_front() {
            r.bytes -= c.byte_cost
        }
    }
    r.notify.notify_waiters();
}
