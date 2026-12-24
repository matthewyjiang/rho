use std::{
    num::NonZeroUsize,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};

use pretty_assertions::assert_eq;
use tokio::time::Instant;

use crate::{
    model::{ContentBlock, Message, ModelIdentity, ModelResponse},
    provider::{ScriptedProvider, ScriptedTurn},
    CompactionFuture, CompactionOutput, CompactionPolicy, CompactionRequest, Compactor, Error,
    ModelRequestGate, ModelRequestGateFuture, ModelRequestPermit, ProviderError, ProviderErrorKind,
    Retryability, Rho, Run, RunEvent, SessionId, SessionOptions, UserInput,
};

/// Beyond any wait of the default retries, on the paused clock.
const VIRTUAL_TIMEOUT: Duration = Duration::from_secs(600);

/// Fails its first `failures` calls with `error`, then shortens history.
struct FlakyCompactor {
    failures: usize,
    error: ProviderError,
    calls: Arc<AtomicUsize>,
}

impl Compactor for FlakyCompactor {
    fn compact<'a>(&'a self, _request: CompactionRequest) -> CompactionFuture<'a> {
        Box::pin(async move {
            if self.calls.fetch_add(1, Ordering::SeqCst) < self.failures {
                return Err(self.error.clone().into());
            }
            CompactionOutput::new(vec![Message::user_text("summary")])
        })
    }
}

/// Admits at once and counts the permits still held.
#[derive(Default)]
struct CountingGate(Arc<AtomicUsize>);

struct Held(Arc<AtomicUsize>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl ModelRequestGate for CountingGate {
    fn admit<'a>(&'a self, _session_id: &'a SessionId) -> ModelRequestGateFuture<'a> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            ModelRequestPermit::holding(Held(Arc::clone(&self.0)))
        })
    }
}

fn down(retryability: Retryability) -> ProviderError {
    ProviderError::new(ProviderErrorKind::Unavailable, "down", retryability)
}

/// What makes the run compact.
#[derive(Clone, Copy, Debug)]
enum Compacts {
    Automatically,
    AfterOverflow,
}

struct Started {
    run: Run,
    calls: Arc<AtomicUsize>,
    permits: Arc<AtomicUsize>,
}

async fn start(
    compacts: Compacts,
    failures: usize,
    error: ProviderError,
    max_retries: Option<u32>,
) -> Started {
    let done = ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::Text(
        "done".into(),
    )]));
    let (threshold, turns) = match compacts {
        Compacts::Automatically => (3, vec![done]),
        Compacts::AfterOverflow => {
            let overflow = ScriptedTurn::failed(ProviderError::new(
                ProviderErrorKind::ContextOverflow,
                "too large",
                Retryability::Permanent,
            ));
            (usize::MAX, vec![overflow, done])
        }
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let gate = CountingGate::default();
    let permits = Arc::clone(&gate.0);
    let mut builder = Rho::builder()
        .provider(ScriptedProvider::new(
            ModelIdentity::new("scripted", "test", "model"),
            turns,
        ))
        .compactor(FlakyCompactor {
            failures,
            error,
            calls: Arc::clone(&calls),
        })
        .compaction_policy(CompactionPolicy::after_messages(
            NonZeroUsize::new(threshold).unwrap(),
        ))
        .model_request_gate_shared(Arc::new(gate));
    if let Some(max_retries) = max_retries {
        builder = builder.provider_max_retries(max_retries);
    }
    let session = builder
        .build()
        .unwrap()
        .session(SessionOptions::new().history(vec![
            Message::user_text("old ".repeat(2_000)),
            Message::assistant_text("old answer ".repeat(2_000)),
        ]))
        .await
        .unwrap();
    Started {
        run: session.start(UserInput::text("current")).await.unwrap(),
        calls,
        permits,
    }
}

async fn next_event(run: &mut Run) -> Option<RunEvent> {
    tokio::time::timeout(VIRTUAL_TIMEOUT, run.next_event())
        .await
        .expect("run event timed out")
}

/// How a run whose compactor failed went.
#[derive(Debug, PartialEq)]
struct Went {
    /// Each wait: its retry, the most retries, its seconds, and the model
    /// request permits held meanwhile.
    waits: Vec<(u32, u32, u64, usize)>,
    /// Told hosts to discard output because a request is retried.
    resets: usize,
    calls: usize,
    elapsed: u64,
    failed_with: Option<ProviderErrorKind>,
}

// Covers: a compaction the provider refuses ended the turn at once, though a
// refused request waits the outage out. It gets the same retries, waits and
// limit, holds no request permit while it waits, and never has hosts discard
// the finished output before it. A failed overflow recovery still reports the
// overflow.
// Owner: sdk orchestration
#[tokio::test(start_paused = true)]
async fn a_refused_compaction_is_retried_as_a_request_is() {
    let retryable = || down(Retryability::Retryable);
    let unavailable = Some(ProviderErrorKind::Unavailable);
    let overflow = Some(ProviderErrorKind::ContextOverflow);
    use Compacts::{AfterOverflow, Automatically};
    let cases = [
        (Automatically, 3, retryable(), None, &[1, 2, 4][..], None),
        (AfterOverflow, 3, retryable(), None, &[1, 2, 4][..], None),
        (
            Automatically,
            1,
            retryable().with_retry_after(Duration::from_secs(3_600)),
            None,
            &[300][..],
            None,
        ),
        (
            Automatically,
            9,
            retryable(),
            Some(2),
            &[1, 2][..],
            unavailable,
        ),
        (
            AfterOverflow,
            9,
            retryable(),
            Some(2),
            &[1, 2][..],
            overflow,
        ),
        (Automatically, 1, retryable(), Some(0), &[][..], unavailable),
        (
            Automatically,
            1,
            down(Retryability::Permanent),
            None,
            &[][..],
            unavailable,
        ),
    ];
    for (compacts, failures, error, max_retries, waits, failed_with) in cases {
        let case = format!("{compacts:?}, {failures} failures, {max_retries:?}, {error:?}");
        let began = Instant::now();
        let mut started = start(compacts, failures, error, max_retries).await;
        let mut went = Went {
            waits: Vec::new(),
            resets: 0,
            calls: 0,
            elapsed: 0,
            failed_with: None,
        };
        while let Some(event) = next_event(&mut started.run).await {
            match event {
                RunEvent::ProviderRetryScheduled {
                    retry,
                    max_retries,
                    wait,
                } => went.waits.push((
                    retry,
                    max_retries,
                    wait.as_secs(),
                    started.permits.load(Ordering::SeqCst),
                )),
                RunEvent::ProviderStreamReset {
                    reason: crate::ProviderStreamResetReason::RetryableFailure { .. },
                    ..
                } => went.resets += 1,
                _ => {}
            }
        }
        went.elapsed = began.elapsed().as_secs();
        went.calls = started.calls.load(Ordering::SeqCst);
        went.failed_with = match started.run.outcome().await {
            Ok(_) => None,
            Err(Error::Provider(error)) => Some(error.kind()),
            Err(error) => panic!("{case}: unexpected error {error:?}"),
        };

        let limit = max_retries.unwrap_or(crate::DEFAULT_PROVIDER_MAX_RETRIES);
        assert_eq!(
            went,
            Went {
                waits: (1..)
                    .zip(waits)
                    .map(|(retry, wait)| (retry, limit, *wait, 0))
                    .collect(),
                resets: 0,
                calls: waits.len() + 1,
                elapsed: waits.iter().sum(),
                failed_with,
            },
            "{case}"
        );
    }
}

// Covers: a cancel ends the wait to retry a compaction at once, and nothing
// is asked again.
// Owner: sdk orchestration
#[tokio::test(start_paused = true)]
async fn a_cancel_ends_the_wait_to_retry_a_compaction() {
    for compacts in [Compacts::Automatically, Compacts::AfterOverflow] {
        let error = down(Retryability::Retryable).with_retry_after(Duration::from_secs(300));
        let mut started = start(compacts, usize::MAX, error, None).await;
        while !matches!(
            next_event(&mut started.run).await.expect("run ended early"),
            RunEvent::ProviderRetryScheduled { .. }
        ) {}
        let cancelled_at = Instant::now();
        started.run.cancel();
        let outcome = tokio::time::timeout(VIRTUAL_TIMEOUT, started.run.outcome())
            .await
            .expect("cancelled run timed out");

        assert!(
            matches!(outcome, Err(Error::Cancelled)),
            "{compacts:?}: {outcome:?}"
        );
        assert_eq!(
            (cancelled_at.elapsed(), started.calls.load(Ordering::SeqCst)),
            (Duration::ZERO, 1),
            "{compacts:?}"
        );
    }
}
