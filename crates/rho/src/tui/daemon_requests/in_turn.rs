//! The requests that take the session in turn: changes, prompts and rewinds.
//!
//! A change waits for the turn under way, which can take hours. So changes
//! and prompts go to the daemon as they come, without waiting for the answers
//! to those before them: the daemon takes them in the order it reads them. A
//! message for its queue thus reaches it during the turn, behind the settings
//! chosen before it. Every other request waits for all answers first, as does
//! each one sent to a daemon from before the queue, which may not keep the
//! order.
//!
//! Answers are handled in the order the requests went. What a daemon that
//! restarts refused goes again, in the same order, once the session is
//! attached on another connection.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, PoisonError,
    },
};

use futures_util::{future::maybe_done, stream::FuturesOrdered, StreamExt};
use rho_protocol::{
    methods::{SessionConfigure, SessionPromptQueried, SessionRewind, SessionRewindPreview},
    ClientEnvironment, ContentBlock, DaemonFeature, ErrorCode, IdempotencyKey, PromptAuthor,
    SessionChange, SessionConfigureParams, SessionId, SessionPromptParams, SessionPromptQuery,
    SessionRewindParams, SessionRewindPreviewParams, TreeNodeId,
};
use tokio::sync::{mpsc, oneshot, watch};

use super::{
    attached, change_failure, moved_off, on_attachment, rewind_view, Asked, Target, Unanswered,
    LOST,
};
use crate::{
    app::{daemon_client::Link, SettingOrigins},
    tui::{
        daemon_events::{DaemonView, PreviewAsked},
        daemon_failure::DaemonFailure,
    },
};

pub(super) enum Request {
    Configure(Configure),
    Prompt(Prompt),
    Fence(oneshot::Sender<anyhow::Result<()>>),
    /// `rho/session/rewind` of `checkpoint`, held to `tip`.
    Rewind {
        checkpoint: TreeNodeId,
        tip: TreeNodeId,
    },
    /// `rho/session/rewind/preview` of `checkpoint`, asked for as `asked`
    /// says.
    RewindPreview {
        checkpoint: TreeNodeId,
        asked: PreviewAsked,
    },
}

pub(super) struct Configure {
    pub(super) change: SessionChange,
    pub(super) asked: Asked,
    pub(super) pinned: Pinned,
    /// Dropped once the change is answered.
    pub(super) _unanswered: Unanswered,
}

pub(super) struct Prompt {
    pub(super) content: Vec<ContentBlock>,
    pub(super) author: PromptAuthor,
    /// One for every send of this prompt: a daemon that stopped may have
    /// saved it before, and the next one then answers with that turn instead
    /// of running it again.
    pub(super) key: IdempotencyKey,
    pub(super) pinned: Pinned,
    pub(super) result: oneshot::Sender<anyhow::Result<()>>,
}

/// The one connection a request may go on: persistent reasoning belongs to
/// the live session, so neither an opt-in nor a prompt relying on it may
/// travel to a restarted daemon. `None` for any.
pub(super) type Pinned = Option<Arc<Link>>;

/// How a request ended that went to the daemon.
enum Answered {
    Configure(Configure, Option<(Arc<Link>, Result<(), DaemonFailure>)>),
    /// Whoever sent the prompt has the answer.
    Prompt,
    /// The daemon on this connection restarts and applied none of it.
    Again(Retry, Arc<Link>),
}

enum Retry {
    Configure(Configure),
    Prompt(Prompt),
}

type Answer = Pin<Box<dyn Future<Output = Answered> + Send>>;

pub(super) struct InTurn {
    pub(super) target: watch::Receiver<Target>,
    pub(super) views: mpsc::UnboundedSender<DaemonView>,
    /// Set once a change saved rows.
    pub(super) saved_rows: Arc<AtomicBool>,
    pub(super) picks: Arc<Mutex<SettingOrigins>>,
    /// The requests the daemon has yet to answer, in the order they went.
    sent: FuturesOrdered<Answer>,
    /// Those to send again, each with the connection it was refused on. Empty
    /// whenever `sent` is: the last answer sends them.
    again: Vec<(Retry, Arc<Link>)>,
}

impl InTurn {
    pub(super) fn new(
        target: watch::Receiver<Target>,
        views: mpsc::UnboundedSender<DaemonView>,
        saved_rows: Arc<AtomicBool>,
        picks: Arc<Mutex<SettingOrigins>>,
    ) -> Self {
        Self {
            target,
            views,
            saved_rows,
            picks,
            sent: FuturesOrdered::new(),
            again: Vec::new(),
        }
    }

    /// Sends what `requests` brings until its sender is gone.
    pub(super) async fn run(mut self, mut requests: mpsc::UnboundedReceiver<Request>) {
        loop {
            tokio::select! {
                biased;
                Some(answered) = self.sent.next() => self.settle(answered).await,
                // Nothing goes ahead of what goes again.
                request = requests.recv(), if self.again.is_empty() => match request {
                    Some(request) => self.take(request).await,
                    None => return,
                },
            }
        }
    }

    async fn take(&mut self, request: Request) {
        let overtakes = match &*self.target.borrow() {
            Target::Attached { link, .. } => link.names(DaemonFeature::PromptQueue),
            Target::Unopened | Target::Reconnecting | Target::Ended => false,
        };
        match request {
            Request::Configure(configure) if overtakes => {
                self.send(Retry::Configure(configure)).await;
            }
            Request::Prompt(prompt) if overtakes => self.send(Retry::Prompt(prompt)).await,
            request => {
                self.settle_all().await;
                match request {
                    Request::Configure(configure) => self.send(Retry::Configure(configure)).await,
                    Request::Prompt(prompt) => self.send(Retry::Prompt(prompt)).await,
                    Request::Fence(done) => {
                        let _ = done.send(Ok(()));
                    }
                    Request::Rewind { checkpoint, tip } => self.rewind(checkpoint, tip).await,
                    Request::RewindPreview { checkpoint, asked } => {
                        self.preview_rewind(checkpoint, asked).await;
                    }
                }
            }
        }
    }

    async fn settle_all(&mut self) {
        while let Some(answered) = self.sent.next().await {
            self.settle(answered).await;
        }
    }

    /// Writes `request` to the session's connection; its answer joins
    /// `sent`.
    async fn send(&mut self, request: Retry) {
        let attached = attached(&mut self.target).await;
        let mut answer = Box::pin(maybe_done(match request {
            Retry::Configure(configure) => Box::pin(ask_configure(configure, attached)) as Answer,
            Retry::Prompt(prompt) => Box::pin(ask_prompt(prompt, attached)),
        }));
        // The first poll writes it, so none sent later is written before.
        let _ = futures_util::poll!(answer.as_mut());
        self.sent.push_back(Box::pin(async move {
            answer.as_mut().await;
            answer
                .as_mut()
                .take_output()
                .expect("the answer is taken once")
        }));
    }

    async fn settle(&mut self, answered: Answered) {
        match answered {
            Answered::Prompt => {}
            Answered::Configure(configure, answer) => self.configured(configure, answer).await,
            Answered::Again(request, link) => self.again.push((request, link)),
        }
        if self.sent.is_empty() {
            for (request, link) in std::mem::take(&mut self.again) {
                moved_off(&mut self.target, &link).await;
                self.send(request).await;
            }
        }
    }

    async fn configured(
        &mut self,
        configure: Configure,
        answer: Option<(Arc<Link>, Result<(), DaemonFailure>)>,
    ) {
        let Configure { change, asked, .. } = configure;
        let error = match answer {
            Some((link, answer)) => {
                link.fence().await;
                answer.err().map(|error| error.to_string())
            }
            None => Some(LOST.to_owned()),
        };
        let saves_rows = matches!(
            change,
            SessionChange::Context { .. } | SessionChange::AddDirectory { .. }
        );
        if error.is_none() && saves_rows {
            self.saved_rows.store(true, Ordering::Relaxed);
        }
        if let Asked::ByApp { made_on } = asked {
            if let (None, Some(made_on)) = (&error, made_on) {
                self.picks
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .choose(&change, made_on);
            }
            let _ = self.views.send(DaemonView::ConfigureFinished {
                refused: error.is_some(),
            });
        }
        if let Some(error) = error {
            let failure = change_failure(&change);
            let _ = self
                .views
                .send(DaemonView::Error(format!("{failure}: {error}")));
        }
        // OptionsChanged, not an optimistic local update, is authoritative.
        // The response describes the same change.
    }

    /// What became of the files every client reads in the notice the daemon
    /// sends; a conversation that moved on since the preview is previewed
    /// again.
    async fn rewind(&mut self, checkpoint: TreeNodeId, tip: TreeNodeId) {
        let answer = on_attachment(&mut self.target, |link, session| {
            let params = SessionRewindParams::new(session, checkpoint.clone(), tip.clone());
            async move { link.ask::<SessionRewind>(&params).await }
        })
        .await;
        let answer = match answer {
            Some((link, answer)) => {
                link.fence().await;
                Some(answer)
            }
            None => None,
        };
        if let Some(view) = rewind_view(answer, checkpoint) {
            let _ = self.views.send(view);
        }
    }

    async fn preview_rewind(&mut self, checkpoint: TreeNodeId, asked: PreviewAsked) {
        let answer = on_attachment(&mut self.target, |link, session| {
            let params = SessionRewindPreviewParams::new(session, checkpoint.clone());
            async move { link.ask::<SessionRewindPreview>(&params).await }
        })
        .await;
        // Fenced as a rewind is, so a turn's end read before the answer
        // reaches the App first, and does not close the confirmation it
        // opens.
        let answer = match answer {
            Some((link, answer)) => {
                link.fence().await;
                answer.map(Box::new).map_err(|error| error.to_string())
            }
            None => Err(LOST.to_owned()),
        };
        let _ = self.views.send(DaemonView::RewindPreview {
            checkpoint,
            asked,
            answer,
        });
    }
}

/// The connection and session a request goes to, if it may go there.
fn unless_pinned_elsewhere(
    attached: Option<(Arc<Link>, SessionId)>,
    pinned: &Pinned,
) -> Option<(Arc<Link>, SessionId)> {
    attached.filter(|(link, _)| match pinned {
        Some(pinned) => Arc::ptr_eq(link, pinned),
        None => true,
    })
}

fn goes_again<T>(answer: &Result<T, DaemonFailure>, pinned: &Pinned) -> bool {
    let stopping = Some(ErrorCode::DaemonStopping);
    pinned.is_none() && matches!(answer, Err(error) if error.error_code() == stopping)
}

async fn ask_configure(configure: Configure, attached: Option<(Arc<Link>, SessionId)>) -> Answered {
    let Some((link, session)) = unless_pinned_elsewhere(attached, &configure.pinned) else {
        return Answered::Configure(configure, None);
    };
    let params = SessionConfigureParams {
        session,
        change: configure.change.clone(),
    };
    let answer = link.ask::<SessionConfigure>(&params).await;
    if goes_again(&answer, &configure.pinned) {
        return Answered::Again(Retry::Configure(configure), link);
    }
    Answered::Configure(configure, Some((link, answer.map(|_| ()))))
}

/// Tells whoever sent `prompt` at once: the answers before it may take until
/// the turn's end.
async fn ask_prompt(prompt: Prompt, attached: Option<(Arc<Link>, SessionId)>) -> Answered {
    let Some((link, session)) = unless_pinned_elsewhere(attached, &prompt.pinned) else {
        let _ = prompt.result.send(Err(anyhow::anyhow!(LOST)));
        return Answered::Prompt;
    };
    let query = SessionPromptQuery::new(SessionPromptParams {
        session,
        content: prompt.content.clone(),
        timeout_ms: None,
        environment: ClientEnvironment::of_this_process(),
        idempotency_key: Some(prompt.key.clone()),
        grant: None,
        author: prompt.author,
    });
    // What the person writes waits its turn. A workflow the hub starts does
    // not: its row says at once that the session is busy.
    let query = match prompt.author {
        PromptAuthor::Person => query.queued(),
        _ => query,
    };
    let answer = link.ask::<SessionPromptQueried>(&query).await;
    if goes_again(&answer, &prompt.pinned) {
        return Answered::Again(Retry::Prompt(prompt), link);
    }
    link.fence().await;
    let _ = prompt
        .result
        .send(answer.map(|_| ()).map_err(anyhow::Error::new));
    Answered::Prompt
}
