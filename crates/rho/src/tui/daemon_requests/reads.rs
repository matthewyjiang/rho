//! The control worker's reads: requests that change nothing, so they go
//! at once rather than one after another.

use std::future::Future;

use futures_util::{stream::FuturesUnordered, StreamExt};

use rho_protocol::{
    methods::{SessionBackgroundEnded, SessionInspect, SessionMcp, SessionProcesses},
    ProcessOutputParams, SessionBackgroundEndedParams, SessionInspectParams, SessionMcpParams,
    SessionProcessesParams, SessionReport,
};
use tokio::sync::{mpsc, watch};

use super::{
    jobs_follow::JobsFollow, on_attachment, report_answer, settle::with_client, Change, Control,
    Target, LOST,
};
use crate::{
    app::{daemon_client::Daemon, machines_sync::View},
    tui::{
        daemon_background::BackgroundUpdate, daemon_events::DaemonView,
        missing_hooks::MissingHooksOf, sync_state::SyncUpdate,
    },
};

/// A control request that only reads; its answer arrives as a view.
#[derive(Debug, PartialEq)]
pub(super) enum Read {
    ChildSessions(crate::tui::child_sessions::Lookup),
    Mcp,
    Jobs,
    /// The session's processes, and the output named, if any.
    Processes(Option<ProcessOutputParams>),
    /// The session's ended background work.
    BackgroundEnded,
    Inspect(SessionReport),
    /// The hooks the session runs without; unanswered while the daemon does
    /// not say.
    MissingHooks(MissingHooksOf),
    /// What this machine syncs.
    Sync,
}

impl Read {
    /// Sends this read where `target` says, and its answer to `views`; a
    /// job read is answered from `jobs` while it follows the list.
    pub(super) async fn answer(
        self,
        mut target: watch::Receiver<Target>,
        daemon: &Daemon,
        jobs: &JobsFollow,
        views: &mpsc::UnboundedSender<DaemonView>,
    ) {
        let view = match self {
            Self::ChildSessions(lookup) => {
                // An optional title can take a walk through the whole session
                // list. It must not hold up a change behind the read barrier.
                let views = views.clone();
                tokio::spawn(async move {
                    tokio::select! {
                        () = views.closed() => {}
                        update = lookup.read(&mut target) => {
                            let _ = views.send(DaemonView::ChildSessions(update));
                        }
                    }
                });
                return;
            }
            Self::Mcp => {
                let answer = on_attachment(&mut target, |link, session| async move {
                    link.ask::<SessionMcp>(&SessionMcpParams { session }).await
                })
                .await;
                DaemonView::McpInventory(match answer {
                    Some((_, answer)) => answer
                        .map(Box::new)
                        .map_err(|error| format!("could not read session MCP inventory: {error}")),
                    None => Err(LOST.to_owned()),
                })
            }
            Self::Jobs => jobs.read(target, daemon, views).await,
            Self::Processes(output) => {
                let answer = on_attachment(&mut target, |link, session| {
                    let output = output.clone();
                    async move {
                        link.ask::<SessionProcesses>(&SessionProcessesParams { session, output })
                            .await
                    }
                })
                .await;
                DaemonView::Processes {
                    asked: output,
                    result: match answer {
                        Some((_, answer)) => answer.map_err(|error| error.to_string()),
                        None => Err(LOST.to_owned()),
                    },
                }
            }
            Self::BackgroundEnded => {
                let answer = on_attachment(&mut target, |link, session| async move {
                    link.ask::<SessionBackgroundEnded>(&SessionBackgroundEndedParams::new(session))
                        .await
                })
                .await;
                DaemonView::Background(BackgroundUpdate::Ended(match answer {
                    Some((_, answer)) => answer.map_err(|error| error.to_string()),
                    None => Err(LOST.to_owned()),
                }))
            }
            Self::Sync => DaemonView::Sync(SyncUpdate::Read(
                match with_client(&mut target, daemon, |link| async move {
                    View::read(link.client()).await
                })
                .await
                {
                    Some(answer) => answer.map(Box::new).map_err(|error| error.to_string()),
                    None => Err(LOST.to_owned()),
                },
            )),
            Self::MissingHooks(of) => match of.read(&mut target, daemon).await {
                Some(missing) => DaemonView::MissingHooks(missing),
                None => return,
            },
            Self::Inspect(report) => {
                let answer = on_attachment(&mut target, |link, session| async move {
                    link.ask::<SessionInspect>(&SessionInspectParams { session, report })
                        .await
                })
                .await;
                DaemonView::Report {
                    report,
                    result: report_answer(answer),
                }
            }
        };
        let _ = views.send(view);
    }
}

/// The control worker's reads under way, `F` each one's answer.
pub(super) struct Reads<F> {
    reading: FuturesUnordered<F>,
}

impl<F: Future<Output = ()>> Reads<F> {
    pub(super) fn new() -> Self {
        Self {
            reading: FuturesUnordered::new(),
        }
    }

    /// The next change `requests` holds, once every read sent before it
    /// is answered; `None` once `requests` closed. Each read on the way
    /// goes at once, through `start`, beside those still unanswered.
    pub(super) async fn next_change(
        &mut self,
        requests: &mut mpsc::UnboundedReceiver<Control>,
        mut start: impl FnMut(Read) -> F,
    ) -> Option<Change> {
        loop {
            tokio::select! {
                request = requests.recv() => match request? {
                    Control::Read(read) => self.reading.push(start(read)),
                    Control::Change(change) => {
                        while self.reading.next().await.is_some() {}
                        return Some(change);
                    }
                },
                Some(()) = self.reading.next(), if !self.reading.is_empty() => {}
            }
        }
    }
}

#[cfg(test)]
#[path = "reads_tests.rs"]
mod tests;
