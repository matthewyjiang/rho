use super::*;
use tokio::sync::watch;
pub(super) fn test_identity() -> RunArtifactIdentity {
    RunArtifactIdentity {
        agent_id: "alpha".into(),
        agent_fingerprint: "fingerprint".into(),
        provider: "test".into(),
        model: Some("test-model".into()),
        runtime: crate::agent_runtime::AgentRuntime::Rho,
        reasoning: None,
    }
}

pub(super) fn queue_pause(sink: &RunArtifactSink) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (entered_tx, entered_rx) = mpsc::sync_channel(1);
    let (resume_tx, resume_rx) = mpsc::channel();
    assert!(sink
        .tx
        .as_ref()
        .unwrap()
        .try_send(WriterCommand::Pause {
            entered: entered_tx,
            resume: resume_rx,
        })
        .is_ok());
    (entered_rx, resume_tx)
}

// Use the process-session failure bound only around explicit gate signals.
pub(super) const GATE_BUDGET: Duration = Duration::from_secs(30);
impl RunArtifactSink {
    /// A terminal run whose last journal write waits for `resume`.
    pub fn paused_finish(path: PathBuf) -> (watch::Receiver<RunStatus>, mpsc::Sender<()>) {
        let (tx, rx) = watch::channel(RunStatus::default());
        let mut sink = Self::open(path, &test_identity(), "prompt", Some(tx)).unwrap();
        let (entered, resume) = queue_pause(&sink);
        entered.recv_timeout(GATE_BUDGET).unwrap();
        sink.status.state = RunState::Ok;
        sink.status.mark_finished_now();
        sink.finish_with_join_budget(Some(AttachmentEvent::Completed), Duration::ZERO);
        (rx, resume)
    }
}
