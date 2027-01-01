//! Shell commands that take long: their host runs them on once the call has
//! returned.
//!
//! The command moves whole, in one step: its process, what ends its process
//! tree, and its output, both what was read and what is still to come. So
//! either the call owns it or the host does, and its end is told once.

use std::future::Future;
use std::{collections::VecDeque, sync::Arc, time::Duration, time::Instant};

use tokio::{process::Child, sync::mpsc};

use crate::process_stream::StreamKind;

/// A host that runs shell commands on after their call returned, as Rho's
/// background processes do. The shell tool calls it from a Tokio runtime.
pub trait LongCommands: Send + Sync {
    /// Subscribe a newly running child to an early hand-over. Dropping the
    /// future unregisters it. Hosts without manual hand-over need no listener.
    fn hand_over_requested(&self) -> Option<std::pin::Pin<Box<dyn Future<Output = ()> + Send>>> {
        None
    }

    /// Takes over `command`, which still runs, and returns the id the agent
    /// knows it by from now on. The implementor reads its output to the end,
    /// ends it at its timeout, and tells the agent once when it ended.
    /// Dropping it kills the command, but on Unix not what it started: a host
    /// that ends it early kills the process group of [`LongCommand::child`].
    fn take_over(&self, command: LongCommand) -> String;
}

/// A running shell command, on its way from its call to the host.
#[non_exhaustive]
pub struct LongCommand {
    /// The command as the model wrote it.
    pub command: String,
    /// A short name the model gave this command, if any.
    pub title: Option<String>,
    /// Leads a process group of its own on Unix.
    pub child: Child,
    /// Ends the whole process tree, also when dropped.
    #[cfg(windows)]
    pub job: crate::process_supervision::WindowsJob,
    pub started: Instant,
    /// The original timeout on the runtime clock, including time spent
    /// adopting the command. Use this with [`tokio::time::sleep_until`].
    pub deadline: Option<tokio::time::Instant>,
    /// Time left at hand-over. Prefer [`Self::deadline`] so scheduling
    /// the supervisor does not give the command extra time.
    ///
    /// NEXT_MAJOR(rho-tools): remove LongCommand::timeout in favor of deadline.
    pub timeout: Option<Duration>,
    pub output: LongCommandOutput,
    /// Model-only notes about the output, to read again with its end.
    pub note: Option<String>,
}

/// The output of a [`LongCommand`], in raw reads: one may end in the middle
/// of a character, which the stream's next read completes.
#[non_exhaustive]
pub struct LongCommandOutput {
    /// The newest output read so far, oldest first.
    pub read: Vec<(StreamKind, Vec<u8>)>,
    /// Reads before those that are no longer kept.
    pub dropped_reads: u64,
    /// The reads that follow. Ends once both streams did.
    pub rest: mpsc::Receiver<(StreamKind, Vec<u8>)>,
}

/// When a shell tool's commands go to the host, and to which.
#[derive(Clone)]
pub(crate) struct HandOverRule {
    pub(crate) after: Duration,
    pub(crate) host: Arc<dyn LongCommands>,
}

/// The rule for one command.
pub(crate) struct HandOver {
    pub(crate) rule: HandOverRule,
    /// The command as the model wrote it.
    pub(crate) command: String,
    pub(crate) title: Option<String>,
    pub(crate) after: Option<Arc<crate::shell_command_hooks::Completion>>,
}

impl HandOver {
    /// Register synchronously, once the child is running. An earlier deadline
    /// disables only the timer, not a user's request.
    pub(crate) fn when(
        command: Option<&Self>,
        timeout: Option<Duration>,
    ) -> impl Future<Output = HandOverReason> + 'static {
        let requested = command.and_then(|to| to.rule.host.hand_over_requested());
        let after = command
            .map(|to| to.rule.after)
            .filter(|after| timeout.is_none_or(|limit| limit > *after));
        let timer = after.map(|after| (after, tokio::time::sleep(after)));
        async move {
            let automatic = async {
                let Some((after, timer)) = timer else {
                    return std::future::pending().await;
                };
                timer.await;
                HandOverReason::Timer(after)
            };
            let Some(requested) = requested else {
                return automatic.await;
            };
            tokio::select! {
                () = requested => HandOverReason::Requested,
                reason = automatic => reason,
            }
        }
    }
}

/// What ends a command's process tree once its supervisor let it go: nothing
/// but the child's id on Unix.
#[cfg(unix)]
pub(crate) type CommandTree = ();
#[cfg(windows)]
pub(crate) type CommandTree = crate::process_supervision::WindowsJob;

/// The newest output of a command that may be handed over, in the order it
/// was read.
#[derive(Default)]
pub(crate) struct RecentReads {
    reads: VecDeque<(StreamKind, Vec<u8>)>,
    bytes: usize,
    limit: usize,
    dropped: u64,
}

impl RecentReads {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit,
            ..Self::default()
        }
    }

    pub(crate) fn push(&mut self, kind: StreamKind, bytes: &[u8]) {
        self.bytes += bytes.len();
        self.reads.push_back((kind, bytes.to_vec()));
        while self.bytes > self.limit {
            let Some((_, oldest)) = self.reads.pop_front() else {
                break;
            };
            self.bytes -= oldest.len();
            self.dropped += 1;
        }
    }

    pub(crate) fn followed_by(
        self,
        rest: mpsc::Receiver<(StreamKind, Vec<u8>)>,
    ) -> LongCommandOutput {
        LongCommandOutput {
            read: self.reads.into(),
            dropped_reads: self.dropped,
            rest,
        }
    }
}

/// `duration` in words, whole minutes where it has only those.
pub(crate) fn in_words(duration: Duration) -> String {
    let (count, unit) = match duration.as_secs() {
        seconds if seconds > 0 && seconds % 60 == 0 => (seconds / 60, "minute"),
        seconds => (seconds, "second"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural}")
}

/// The reverse of [`in_words`].
fn from_words(words: &str) -> Option<Duration> {
    let (count, unit) = words.split_once(' ')?;
    let seconds = match unit.trim_end_matches('s') {
        "minute" => 60,
        "second" => 1,
        _ => return None,
    };
    let count: u64 = count.parse().ok()?;
    Some(Duration::from_secs(count.checked_mul(seconds)?))
}

#[derive(Clone, Copy)]
pub(crate) enum HandOverReason {
    Timer(Duration),
    Requested,
}

const REQUESTED: &str = "Moved to the background at the user’s request. Still running as process ";
const STILL_RUNNING: &str = "Still running after ";
const NOW_PROCESS: &str = ", now process ";

/// The footer when a command goes on. Scripts also show its last line alone.
pub(crate) fn still_running_line(
    reason: HandOverReason,
    elapsed: Duration,
    process_id: &str,
) -> String {
    let prefix = match reason {
        HandOverReason::Timer(after) => format!("{STILL_RUNNING}{}{NOW_PROCESS}", in_words(after)),
        HandOverReason::Requested => format!("time: {}s\n{REQUESTED}", elapsed.as_secs()),
    };
    format!("{prefix}{process_id}. You'll be told when it ends; `process` can poll or stop it.")
}

/// The output before the footer, and how long the command ran in its call.
pub(crate) fn split_still_running(content: &str) -> Option<(&str, Duration)> {
    let (output, line) = content.rsplit_once("\n\n").unwrap_or(("", content));
    if let Some((time, message)) = line.split_once('\n') {
        message.strip_prefix(REQUESTED)?;
        let seconds = time
            .strip_prefix("time: ")?
            .strip_suffix('s')?
            .parse()
            .ok()?;
        return Some((output, Duration::from_secs(seconds)));
    }
    let (after, _) = line.strip_prefix(STILL_RUNNING)?.split_once(NOW_PROCESS)?;
    Some((output, from_words(after)?))
}

/// Whether `output`, a shell tool's result, is of a command that still runs
/// in the background.
pub fn is_still_running(output: &rho_sdk::tool::ToolOutput) -> bool {
    output
        .structured_content()
        .is_some_and(|data| data.get("process_id").is_some())
}
