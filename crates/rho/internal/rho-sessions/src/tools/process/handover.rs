//! Shell commands that take long: they go on here as `process` tasks, so that
//! one that hangs doesn't hold its agent.

use std::future::Future;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use rho_tools::{LongCommand, LongCommandOutput, LongCommands, StreamKind};
use tokio::{
    sync::{mpsc, watch, Notify},
    time::Instant,
};
use uuid::Uuid;

use super::{
    record::{Record, SharedRecord},
    supervisor::{push, supervise, WholeCharacters},
    types::{KeepWarm, State, Stream},
    ProcessManager, ProcessRole,
};
use rho_other_agents::cli_runtime::child_termination::ProcessTree;

/// How long a shell call waits for its command. Prompt caches live 5 minutes
/// at the least, counted from the last request, so the model's own time must
/// fit in as well; 99% of commands take under 17 s.
pub(crate) const HAND_OVER_AFTER: Duration = Duration::from_secs(2 * 60);

/// How long a handed-over command may print nothing before the agent hears of
/// it, once. Well inside the one-hour prompt cache, so that the notice reads
/// the context from it.
pub(super) const SILENCE_LIMIT: Duration = Duration::from_secs(30 * 60);

/// Whether the agent is to hear that a process prints nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SilenceNotice {
    /// Never: the agent started it as a process, and knows what to expect.
    Off,
    /// Once it was silent for [`SILENCE_LIMIT`].
    Watching,
    /// It was, and the next delivery says so. Output that comes first changes
    /// nothing: the notice may have woken the session, whose turn then needs it.
    Due,
    /// The agent heard it, and won't again.
    Told,
}

/// Only children already subscribed when `notify_waiters` runs hear it.
#[derive(Clone, Default)]
pub(super) struct Foreground {
    requested: Arc<Notify>,
    active: watch::Sender<usize>,
}

struct Subscription(watch::Sender<usize>);

impl Drop for Subscription {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

impl ProcessManager {
    pub fn can_hand_over(&self) -> bool {
        *self.foreground.active.borrow() != 0
    }

    pub fn foreground_changed(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut changes = self.foreground.active.subscribe();
        async move {
            let _ = changes.changed().await;
        }
    }

    pub fn request_hand_over(&self) -> bool {
        let count = self.foreground.active.borrow();
        if *count == 0 {
            return false;
        }
        self.foreground.requested.notify_waiters();
        true
    }
}

impl LongCommands for ProcessManager {
    fn hand_over_requested(&self) -> Option<std::pin::Pin<Box<dyn Future<Output = ()> + Send>>> {
        let subscription = Subscription(self.foreground.active.clone());
        let requested = self.foreground.requested.clone().notified_owned();
        subscription.0.send_modify(|count| *count += 1);
        Some(Box::pin(async move {
            requested.await;
            drop(subscription);
        }))
    }

    /// Lists `command` as a task from now on. The limit on live processes
    /// doesn't stop it: the command runs already.
    fn take_over(&self, command: LongCommand) -> String {
        let id = Uuid::new_v4().to_string();
        let role = ProcessRole::Task {
            keep_warm: KeepWarm::Off,
        };
        let mut record = Record::new(id.clone(), command.command, role);
        let tree = Arc::new(ProcessTree::of_long_command(
            &command.child,
            #[cfg(windows)]
            command.job,
        ));
        let (stop, stop_requests) = mpsc::unbounded_channel();
        record.title = self.display_title(command.title);
        record.state = State::Running;
        record.started = command.started;
        record.stop = Some(stop);
        record.tree = Some(tree.clone());
        record.silence = SilenceNotice::Watching;
        record.note = command.note;
        let LongCommandOutput {
            read,
            dropped_reads,
            rest,
            ..
        } = command.output;
        record.next = dropped_reads;
        let record: SharedRecord = Arc::new(Mutex::new(record));
        let limits = self.limits();
        let mut characters = StreamCharacters::default();
        for (kind, bytes) in read {
            let bytes = characters.of(kind).whole(&bytes);
            if !bytes.is_empty() {
                push(&record, stream(kind), bytes, &limits);
            }
        }
        {
            // The call that hands it over returns this output, or says how
            // much of it.
            let mut record = record.lock().unwrap();
            record.read_to = record.next;
        }
        let (output, outputs) = mpsc::channel(64);
        tokio::spawn(forward(rest, characters, output));
        self.adopt(record.clone());
        tokio::spawn(supervise(
            record,
            command.child,
            super::supervisor::Drain::Bounded,
            outputs,
            stop_requests,
            command.deadline.map(tokio::time::sleep_until),
            limits,
            tree,
            self.exited.clone(),
        ));
        id
    }
}

fn stream(kind: StreamKind) -> Stream {
    match kind {
        StreamKind::Stdout => Stream::Stdout,
        StreamKind::Stderr => Stream::Stderr,
    }
}

/// Characters a read cut in two, by stream.
#[derive(Default)]
struct StreamCharacters {
    stdout: WholeCharacters,
    stderr: WholeCharacters,
}

impl StreamCharacters {
    fn of(&mut self, kind: StreamKind) -> &mut WholeCharacters {
        match kind {
            StreamKind::Stdout => &mut self.stdout,
            StreamKind::Stderr => &mut self.stderr,
        }
    }
}

/// Forwards `reads` as the manager's own reader does, each cut where its
/// UTF-8 is whole, going on from `characters`.
async fn forward(
    mut reads: mpsc::Receiver<(StreamKind, Vec<u8>)>,
    mut characters: StreamCharacters,
    output: mpsc::Sender<(Stream, Vec<u8>)>,
) {
    while let Some((kind, bytes)) = reads.recv().await {
        let bytes = characters.of(kind).whole(&bytes);
        if !bytes.is_empty() && output.send((stream(kind), bytes)).await.is_err() {
            return;
        }
    }
    for (stream, rest) in [
        (Stream::Stdout, characters.stdout.rest()),
        (Stream::Stderr, characters.stderr.rest()),
    ] {
        if !rest.is_empty() {
            let _ = output.send((stream, rest)).await;
        }
    }
}

/// Watches how long a process prints nothing, while its record wants that.
pub(super) struct SilenceWatch {
    record: SharedRecord,
    until: Option<Instant>,
}

impl SilenceWatch {
    pub(super) fn new(record: SharedRecord) -> Self {
        let mut watch = Self {
            record,
            until: None,
        };
        watch.restart();
        watch
    }

    /// The process printed something, or was just handed over.
    pub(super) fn restart(&mut self) {
        let watching = self.record.lock().unwrap().silence == SilenceNotice::Watching;
        self.until = watching.then(|| Instant::now() + SILENCE_LIMIT);
    }

    /// Resolves once it was silent for too long, or never.
    pub(super) async fn passed(&self) {
        match self.until {
            Some(until) => tokio::time::sleep_until(until).await,
            None => std::future::pending().await,
        }
    }

    /// Has the next delivery tell the agent, and wakes who waits for one.
    pub(super) fn tell(&mut self, exited: &tokio::sync::Notify) {
        self.until = None;
        let _delivery = crate::app::notification_delivery::lock();
        self.record.lock().unwrap().silence = SilenceNotice::Due;
        exited.notify_waiters();
    }
}

#[cfg(test)]
#[path = "handover_tests.rs"]
mod tests;
