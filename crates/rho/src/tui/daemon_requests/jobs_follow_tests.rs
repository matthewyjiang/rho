use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{JobChangedNotification, Notification as _},
    BuildId, Client, ClientHello, ClientInfo, DaemonFeature, DaemonInfo, HelloAnswer,
    HelloResponse, JobChangedParams, JobListResponse, JobState, JobSummary, Message, MessageReader,
    MessageWriter, Notification, Request, Response, PROTOCOL_VERSION,
};
use serde_json::{json, Value};
use tokio::{
    io::{DuplexStream, ReadHalf, WriteHalf},
    sync::{mpsc, watch},
};

use super::{Clock, JobsFollow, Now};
use crate::tui::{
    daemon_events::DaemonView,
    daemon_requests::{counted_jobs::tests::job, Target},
};
use rho_daemon_link::daemon::Connection;
use rho_daemon_link::daemon_client::Daemon;

/// Failure bound for each step the test waits for.
const STEP_DEADLINE: Duration = Duration::from_secs(10);

/// The daemon's end of a connection, which the test writes itself.
struct Peer {
    reader: MessageReader<ReadHalf<DuplexStream>>,
    writer: MessageWriter<WriteHalf<DuplexStream>>,
}

impl Peer {
    async fn request(&mut self) -> Request {
        let line = tokio::time::timeout(STEP_DEADLINE, self.reader.read_line())
            .await
            .expect("the client asks within STEP_DEADLINE")
            .unwrap()
            .expect("the client still sends");
        match Message::parse(&line).unwrap() {
            Message::Request(request) => request,
            other => panic!("expected a request, got {other:?}"),
        }
    }

    async fn answer(&mut self, request: Request, result: Value) {
        let response = Response {
            id: Some(request.id),
            outcome: Ok(result),
        };
        self.write(Message::Response(response)).await;
    }

    async fn write(&mut self, message: Message) {
        self.writer.write(&message).await.unwrap();
    }
}

/// A daemon that follows its jobs, and its end of the connection.
async fn connected() -> (Daemon, Peer) {
    let (client, server) = tokio::io::duplex(64 * 1024);
    let (reader, writer) = tokio::io::split(server);
    let mut peer = Peer {
        reader: MessageReader::new(reader),
        writer: MessageWriter::new(writer),
    };
    let hello = ClientHello::frontend(ClientInfo {
        name: "test".into(),
        version: "0".into(),
    });
    let greet = async {
        let request = peer.request().await;
        let response = HelloResponse {
            protocol: PROTOCOL_VERSION,
            daemon: DaemonInfo {
                version: "test".into(),
                pid: 1,
                build: BuildId::of_this_crate(),
            },
            skew: None,
        };
        let answer = HelloAnswer::new(response, [DaemonFeature::JobChanges].into());
        peer.answer(request, serde_json::to_value(answer).unwrap())
            .await;
    };
    let (handshake, ()) = tokio::join!(Client::handshake(client, hello), greet);
    let (client, notifications, hello) = handshake.unwrap();
    let daemon = Daemon::connected(Connection {
        client,
        notifications,
        hello,
    });
    (daemon, peer)
}

fn listed(job: &JobSummary) -> Value {
    let jobs = vec![job.clone()];
    serde_json::to_value(JobListResponse { jobs }).unwrap()
}

fn running(turn: u64) -> JobSummary {
    job("a", JobState::Running, Some(turn))
}

// Covers: after this machine slept with the connection still open, the next
// read follows the list again, so the turn's time is not behind by the
// sleep. A notice of the earlier follow that arrives before the new answer
// is dropped. The reads after that ask nothing more, though the wall clock
// stays ahead of the counted one, as when somebody set it.
// Owner: TUI job follow.
#[tokio::test]
async fn a_read_after_the_machine_slept_follows_the_list_again() {
    let start = Now {
        counted: Instant::now(),
        wall: SystemTime::now(),
    };
    let now = Arc::new(Mutex::new(start));
    let pass = |counted, wall| {
        let mut now = now.lock().unwrap();
        now.counted += Duration::from_secs(counted);
        now.wall += Duration::from_secs(wall);
    };
    let jobs = JobsFollow {
        clock: Clock::of({
            let now = Arc::clone(&now);
            move || *now.lock().unwrap()
        }),
        ..JobsFollow::default()
    };
    let (daemon, mut peer) = connected().await;
    let (views, _views) = mpsc::unbounded_channel();
    let (_target, target) = watch::channel(Target::Unopened);
    let read = || async {
        let read = jobs.read(target.clone(), &daemon, &views);
        let view = tokio::time::timeout(STEP_DEADLINE, read).await;
        match view.expect("the read answers within STEP_DEADLINE") {
            DaemonView::Jobs(jobs) => jobs.unwrap(),
            _ => panic!("a job read answers with jobs"),
        }
    };
    let follow = Some(json!({"follow": true, "finished": "include", "counts_turn_time": true}));

    let (shown, ()) = tokio::join!(read(), async {
        let request = peer.request().await;
        assert_eq!(request.params, follow);
        peer.answer(request, listed(&running(5_000))).await;
    });
    assert_eq!(shown, [running(5_000)]);
    pass(3, 3);
    assert_eq!(read().await, [running(8_000)]);

    pass(1, 3_600);
    let (shown, ()) = tokio::join!(read(), async {
        let request = peer.request().await;
        assert_eq!(request.params, follow);
        let stale = job("a", JobState::WaitingForInput, Some(9_000));
        let params = JobChangedParams::new(vec![stale], vec![]);
        peer.write(Message::Notification(Notification {
            method: JobChangedNotification::NAME.into(),
            params: Some(serde_json::to_value(params).unwrap()),
        }))
        .await;
        peer.answer(request, listed(&running(3_608_000))).await;
        let request = peer.request().await;
        assert_eq!(request.params, Some(json!({})));
        peer.answer(request, listed(&running(3_608_100))).await;
    });
    assert_eq!(shown, [running(3_608_100)]);

    // Asking now would find nobody to answer.
    pass(2, 2);
    assert_eq!(read().await, [running(3_610_100)]);
}
