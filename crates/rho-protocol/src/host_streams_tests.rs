use std::num::NonZeroU32;

use pretty_assertions::assert_eq;

use super::*;

/// A read of `stream` from `offset` of at most `max` bytes.
fn read(stream: &HostStreamId, offset: u64, max: u32) -> HostStreamReadParams {
    HostStreamReadParams::new(stream.clone(), offset, NonZeroU32::new(max).unwrap())
}

/// What a read answered: its bytes, decoded, and its ending.
fn answered(response: HostStreamReadResponse) -> (Vec<u8>, Option<HostStreamEnd>) {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&response.data)
        .unwrap();
    (bytes, response.end)
}

fn code(error: &RpcError) -> Option<ErrorCode> {
    error.error_code()
}

// Covers: reads hand a stream's bytes over in order, no more than each
// asks for, from where the last one stopped; the read that takes the last
// bytes carries the ending, after which the stream is gone; and a read
// from another offset, as after a read the client dropped, is refused
// without losing the stream's place.
// Owner: protocol host streams.
#[tokio::test]
async fn reads_hand_over_the_bytes_in_order_then_the_ending() {
    let streams = HostStreams::default();
    let mut writer = streams.open(StreamPacing::Bulk).unwrap();
    let stream = writer.id().clone();
    let writing = tokio::spawn(async move {
        writer.write(b"hello ".to_vec()).await.unwrap();
        writer.write(b"world".to_vec()).await.unwrap();
        writer.finish();
    });

    let first = answered(streams.read(read(&stream, 0, 4)).await.unwrap());
    let lost = streams.read(read(&stream, 0, 4)).await.unwrap_err();
    writing.await.unwrap();
    let rest = answered(streams.read(read(&stream, 4, 100)).await.unwrap());
    let gone = streams.read(read(&stream, 11, 100)).await.unwrap_err();

    assert_eq!(first, (b"hell".to_vec(), None));
    assert_eq!(code(&lost), Some(ErrorCode::InvalidParams));
    assert_eq!(rest, (b"o world".to_vec(), Some(HostStreamEnd::Done)));
    assert_eq!(code(&gone), Some(ErrorCode::InvalidParams));
}

// Covers: closing a stream answers the read waiting on it as closed and
// tells the writer, whose work then stops; a second read while one waits
// is refused.
// Owner: protocol host streams.
#[tokio::test]
async fn closing_a_stream_answers_its_waiting_read_and_stops_its_writer() {
    let streams = HostStreams::default();
    let mut writer = streams.open(StreamPacing::Bulk).unwrap();
    let stream = writer.id().clone();
    let waiting = tokio::spawn({
        let streams = streams.clone();
        let stream = stream.clone();
        async move { streams.read(read(&stream, 0, 10)).await }
    });
    // The test's runtime has one thread: the read takes the stream and
    // waits before this goes on.
    tokio::task::yield_now().await;
    let second = streams.read(read(&stream, 0, 10)).await.unwrap_err();

    streams.close(&stream);

    assert_eq!(code(&second), Some(ErrorCode::InvalidParams));
    assert_eq!(
        answered(waiting.await.unwrap().unwrap()),
        (Vec::new(), Some(HostStreamEnd::Closed))
    );
    writer.closed().await;
    assert_eq!(writer.write(b"late".to_vec()).await, Err(HostStreamClosed));
}

// Covers: once its connection stops reading, every stream closes, a read
// waiting on one answers as closed, and no stream opens any more, so none
// outlives the connection.
// Owner: protocol host streams.
#[tokio::test]
async fn a_connection_that_left_closes_its_streams_and_opens_none() {
    let streams = HostStreams::default();
    let writer = streams.open(StreamPacing::Bulk).unwrap();
    let idle = streams.open(StreamPacing::Bulk).unwrap();
    let stream = writer.id().clone();
    let waiting = tokio::spawn({
        let streams = streams.clone();
        async move { streams.read(read(&stream, 0, 10)).await }
    });
    tokio::task::yield_now().await;

    streams.leave();

    assert_eq!(
        answered(waiting.await.unwrap().unwrap()),
        (Vec::new(), Some(HostStreamEnd::Closed))
    );
    idle.closed().await;
    writer.closed().await;
    assert_eq!(
        streams
            .open(StreamPacing::Bulk)
            .err()
            .as_ref()
            .and_then(code),
        Some(ErrorCode::InvalidRequest)
    );
}

// Covers: a connection holds at most HOST_STREAM_LIMIT streams open, and
// the call that would open one more learns the limit; a stream whose
// ending was read frees its place.
// Owner: protocol host streams.
#[tokio::test]
async fn a_connection_holds_at_most_the_limit_of_streams() {
    let streams = HostStreams::default();
    let mut writers: Vec<_> = (0..HOST_STREAM_LIMIT)
        .map(|_| streams.open(StreamPacing::Bulk).unwrap())
        .collect();

    let refused = streams.open(StreamPacing::Bulk).err().unwrap();
    let ended = writers.pop().unwrap();
    let stream = ended.id().clone();
    ended.finish();
    streams.read(read(&stream, 0, 1)).await.unwrap();

    assert_eq!(code(&refused), Some(ErrorCode::TooManyHostStreams));
    assert_eq!(
        refused.data,
        Some(serde_json::json!({"limit": HOST_STREAM_LIMIT}))
    );
    assert!(streams.open(StreamPacing::Bulk).is_ok());
}

// Covers: a writer dropped before it ended the stream, as when the work
// behind it panicked, ends the stream as failed rather than done, so a
// client never takes a cut-off file for a whole one.
// Owner: protocol host streams.
#[tokio::test]
async fn a_writer_dropped_without_ending_fails_the_stream() {
    let streams = HostStreams::default();
    let mut writer = streams.open(StreamPacing::Bulk).unwrap();
    let stream = writer.id().clone();
    writer.write(b"part".to_vec()).await.unwrap();
    drop(writer);

    let (bytes, end) = answered(streams.read(read(&stream, 0, 100)).await.unwrap());

    assert_eq!(bytes, b"part");
    assert!(matches!(end, Some(HostStreamEnd::Failed { .. })), "{end:?}");
}

// Covers: a stream holds at most what its pacing lets it no read took, 1
// MiB or an interactive stream's 64 KiB, beyond which a write waits, and a
// read's bytes give the writer that room back.
// Owner: protocol host streams.
#[tokio::test]
async fn a_write_waits_for_room_that_reads_give_back() {
    for (pacing, buffer) in [
        (StreamPacing::Bulk, BUFFER_BYTES),
        (StreamPacing::Interactive, INTERACTIVE_BUFFER_BYTES),
    ] {
        let streams = HostStreams::default();
        let mut writer = streams.open(pacing).unwrap();
        let stream = writer.id().clone();
        let writing = tokio::spawn(async move { writer.write(vec![7; buffer + 10]).await });
        tokio::task::yield_now().await;
        let waited = !writing.is_finished();

        let (bytes, _) = answered(streams.read(read(&stream, 0, 100)).await.unwrap());

        assert!(
            waited,
            "{pacing:?}: a write past the buffer went on without a read"
        );
        assert_eq!(bytes, vec![7; 100], "{pacing:?}");
        assert_eq!(writing.await.unwrap(), Ok(()), "{pacing:?}");
    }
}

// Covers: a read of an interactive stream that waited for bytes waits up
// to INTERACTIVE_LINGER more for the rest of their burst, so a burst goes
// in one answer, while a bulk stream's answers at once; bytes that come
// after the linger go in the next read.
// Owner: protocol host streams.
#[tokio::test(start_paused = true)]
async fn an_interactive_read_lingers_for_the_rest_of_a_burst() {
    let within = INTERACTIVE_LINGER / 2;
    for (pacing, first_answer) in [
        (StreamPacing::Bulk, b"a".to_vec()),
        (StreamPacing::Interactive, b"ab".to_vec()),
    ] {
        let streams = HostStreams::default();
        let mut writer = streams.open(pacing).unwrap();
        let stream = writer.id().clone();
        let writing = tokio::spawn(async move {
            writer.write(b"a".to_vec()).await.unwrap();
            // timing-ok: paused clock; the burst's gap is data, inside the linger.
            tokio::time::sleep(within).await;
            writer.write(b"b".to_vec()).await.unwrap();
            // timing-ok: paused clock; this gap is data, past the linger.
            tokio::time::sleep(INTERACTIVE_LINGER * 2).await;
            writer.write(b"c".to_vec()).await.unwrap();
            writer
        });

        let first = answered(streams.read(read(&stream, 0, 100)).await.unwrap());
        let writer = writing.await.unwrap();
        writer.exited(0);
        let at = first.0.len() as u64;
        let rest = answered(streams.read(read(&stream, at, 100)).await.unwrap());

        assert_eq!(first, (first_answer.clone(), None), "{pacing:?}");
        let mut whole = first.0;
        whole.extend(rest.0);
        assert_eq!(
            (whole, rest.1),
            (b"abc".to_vec(), Some(HostStreamEnd::exited(0))),
            "{pacing:?}"
        );
    }
}

// Covers: try_write never waits: it hands over bytes that fit the room
// the stream has left, refuses whole bytes that do not fit, taking none of
// the room, so a smaller write and the reads go on, gets that room back
// from a read, and says closed once the client closed the stream.
// Owner: protocol host streams.
#[tokio::test]
async fn try_write_hands_over_all_or_nothing_without_waiting() {
    let streams = HostStreams::default();
    let mut writer = streams.open(StreamPacing::Bulk).unwrap();
    let stream = writer.id().clone();

    let filled = writer.try_write(vec![1; BUFFER_BYTES - 1]);
    let too_much = writer.try_write(vec![2; 2]);
    let last = writer.try_write(vec![3]);
    let full = writer.try_write(vec![4]);
    let (bytes, _) = answered(streams.read(read(&stream, 0, 10)).await.unwrap());
    let after_read = writer.try_write(vec![5; 10]);
    streams.close(&stream);
    let closed = writer.try_write(vec![6]);

    assert_eq!(
        (filled, too_much, last, full),
        (
            Ok(()),
            Err(TryWriteError::Full),
            Ok(()),
            Err(TryWriteError::Full)
        )
    );
    assert_eq!(bytes, vec![1; 10]);
    assert_eq!((after_read, closed), (Ok(()), Err(TryWriteError::Closed)));
}

// Covers: a read dropped while it waits, as a service's own timeout
// drops one, hands the stream back, so the next read gets its bytes rather
// than being refused as a second read.
// Owner: protocol host streams.
#[tokio::test]
async fn a_read_dropped_while_waiting_hands_the_stream_back() {
    let streams = HostStreams::default();
    let mut writer = streams.open(StreamPacing::Bulk).unwrap();
    let stream = writer.id().clone();
    tokio::select! {
        biased;
        _ = streams.read(read(&stream, 0, 10)) => unreachable!("nothing was written"),
        () = tokio::task::yield_now() => {}
    }
    writer.write(b"after".to_vec()).await.unwrap();

    let (bytes, end) = answered(streams.read(read(&stream, 0, 10)).await.unwrap());

    assert_eq!((bytes, end), (b"after".to_vec(), None));
}

// Covers: a read woken by bytes and a close at once answers the close,
// so every read after a close carries an ending rather than bytes the
// client then cannot read past.
// Owner: protocol host streams.
#[tokio::test]
async fn a_read_woken_by_bytes_and_a_close_at_once_answers_closed() {
    let streams = HostStreams::default();
    let mut writer = streams.open(StreamPacing::Bulk).unwrap();
    let stream = writer.id().clone();
    let waiting = tokio::spawn({
        let streams = streams.clone();
        let stream = stream.clone();
        async move { streams.read(read(&stream, 0, 10)).await }
    });
    // The test's runtime has one thread: the read waits before this goes
    // on, and wakes only after both.
    tokio::task::yield_now().await;
    writer.write(b"late".to_vec()).await.unwrap();
    streams.close(&stream);

    assert_eq!(
        answered(waiting.await.unwrap().unwrap()),
        (Vec::new(), Some(HostStreamEnd::Closed))
    );
}

/// Opens a stream for each host call, then fails it, as a file read that
/// cannot open its file would.
struct FailingHost;

impl crate::HostService for FailingHost {
    async fn host_info(
        &self,
        caller: crate::Caller,
        _: crate::methods::HostInfoParams,
    ) -> Result<crate::methods::HostInfo, RpcError> {
        let _writer = caller.open_stream()?;
        Err(RpcError::new(ErrorCode::InvalidParams, "no such file"))
    }
}

// Covers: a host call that fails after opening a stream closes it: its
// client never learned the id, so the stream would otherwise hold one of
// the connection's HOST_STREAM_LIMIT places until the connection ends.
// Owner: protocol host calls.
#[tokio::test]
async fn a_failed_host_call_closes_the_streams_it_opened() {
    let streams = HostStreams::default();
    let client = crate::ClientInfo {
        name: "test".to_owned(),
        version: "0".to_owned(),
    };
    let caller = crate::Caller::with_streams(crate::ConnectionId::next(), client, streams.clone());
    for _ in 0..=HOST_STREAM_LIMIT {
        let call = crate::server_host::HostCall::Info(crate::methods::HostInfoParams::default());
        let failed = call.run(&FailingHost, caller.for_call()).await.unwrap_err();
        assert_eq!(code(&failed), Some(ErrorCode::InvalidParams));
    }

    assert!(streams.open(StreamPacing::Bulk).is_ok());
}

/// Starts `params` reading `streams` on a task of its own, and lets it
/// take its place before going on: the test's runtime has one thread.
async fn waiting(
    streams: &HostStreams,
    params: HostStreamReadParams,
) -> tokio::task::JoinHandle<Result<HostStreamReadResponse, RpcError>> {
    let read = tokio::spawn({
        let streams = streams.clone();
        async move { streams.read(params).await }
    });
    tokio::task::yield_now().await;
    read
}

/// What a read answered, with where its bytes started.
async fn answered_at(
    read: tokio::task::JoinHandle<Result<HostStreamReadResponse, RpcError>>,
) -> (Vec<u8>, Option<HostStreamEnd>, Option<u64>) {
    let response = read.await.unwrap().unwrap();
    let offset = response.offset;
    let (bytes, end) = answered(response);
    (bytes, end, offset)
}

// Covers: a queued read waits behind the read that waits already and
// takes the bytes after it, from an `offset` behind where it starts, and
// each answer says where its bytes start; past HOST_STREAM_READS_WAITING
// reads, or without `queue`, a read is still refused, and one from past
// the stream's place too.
// Owner: protocol host streams.
#[tokio::test]
async fn a_queued_read_takes_the_bytes_after_the_read_ahead_of_it() {
    let streams = HostStreams::default();
    let mut writer = streams.open(StreamPacing::Bulk).unwrap();
    let stream = writer.id().clone();
    let mut reads = vec![waiting(&streams, read(&stream, 0, 10)).await];
    for _ in 1..HOST_STREAM_READS_WAITING {
        reads.push(waiting(&streams, read(&stream, 0, 10).queued()).await);
    }

    let over = streams
        .read(read(&stream, 0, 10).queued())
        .await
        .unwrap_err();
    let mut answers = Vec::new();
    for (index, read) in reads.into_iter().enumerate() {
        writer.write(vec![b'a' + index as u8; 2]).await.unwrap();
        answers.push(answered_at(read).await);
    }
    let ahead = streams
        .read(read(&stream, 99, 10).queued())
        .await
        .unwrap_err();

    assert_eq!(code(&over), Some(ErrorCode::InvalidParams));
    assert_eq!(
        answers,
        (0..HOST_STREAM_READS_WAITING as u8)
            .map(|index| (vec![b'a' + index; 2], None, Some(2 * u64::from(index))))
            .collect::<Vec<_>>()
    );
    assert_eq!(code(&ahead), Some(ErrorCode::InvalidParams));
}

// Covers: the reads queued behind the one that answers a stream's end
// answer that end too, with no bytes, and closing a stream answers every
// read waiting on it, queued ones included; neither leaves a read waiting.
// Owner: protocol host streams.
#[tokio::test]
async fn every_waiting_read_hears_how_the_stream_ended() {
    let streams = HostStreams::default();
    let mut ending = streams.open(StreamPacing::Bulk).unwrap();
    let closing = streams.open(StreamPacing::Bulk).unwrap();
    let (ended, closed) = (ending.id().clone(), closing.id().clone());
    let reads = [
        waiting(&streams, read(&ended, 0, 10)).await,
        waiting(&streams, read(&ended, 0, 10).queued()).await,
        waiting(&streams, read(&closed, 0, 10)).await,
        waiting(&streams, read(&closed, 0, 10).queued()).await,
    ];

    ending.write(b"last".to_vec()).await.unwrap();
    ending.finish();
    streams.close(&closed);
    let mut answers = Vec::new();
    for read in reads {
        answers.push(answered_at(read).await);
    }

    assert_eq!(
        answers,
        [
            (b"last".to_vec(), Some(HostStreamEnd::Done), Some(0)),
            (Vec::new(), Some(HostStreamEnd::Done), Some(4)),
            (Vec::new(), Some(HostStreamEnd::Closed), Some(0)),
            (Vec::new(), Some(HostStreamEnd::Closed), None),
        ]
    );
    assert!(!streams.is_open(&ended));
    // A queued read that reached the daemon after the end, as one the
    // client sent before it heard of it.
    let late = streams.read(read(&ended, 4, 10).queued()).await.unwrap();
    assert_eq!(
        answered(late.clone()),
        (Vec::new(), Some(HostStreamEnd::Closed))
    );
    assert_eq!(late.offset, None);
}

// Covers: a queued read the client stopped waiting on, as a dropped call,
// gives its place in line back, so the stream takes another.
// Owner: protocol host streams.
#[tokio::test]
async fn a_queued_read_dropped_while_waiting_gives_its_place_back() {
    let streams = HostStreams::default();
    let mut writer = streams.open(StreamPacing::Bulk).unwrap();
    let stream = writer.id().clone();
    let first = waiting(&streams, read(&stream, 0, 10)).await;
    let dropped = waiting(&streams, read(&stream, 0, 10).queued()).await;
    dropped.abort();
    let _ = dropped.await;

    let again = waiting(&streams, read(&stream, 0, 10).queued()).await;
    writer.write(b"ab".to_vec()).await.unwrap();
    let first = answered_at(first).await;
    writer.write(b"cd".to_vec()).await.unwrap();

    assert_eq!(first, (b"ab".to_vec(), None, Some(0)));
    assert_eq!(answered_at(again).await, (b"cd".to_vec(), None, Some(2)));
}

// Covers: a stream whose end one read answered, kept open for the reads
// queued behind it, closes once those are dropped before answering, so it
// does not hold one of the connection's HOST_STREAM_LIMIT places.
// Owner: protocol host streams.
#[tokio::test]
async fn an_ended_stream_whose_queued_reads_were_dropped_closes() {
    let streams = HostStreams::default();
    let writer = streams.open(StreamPacing::Bulk).unwrap();
    let stream = writer.id().clone();
    // Read here, not on a task, so the queued read cannot run between
    // the end and its drop: the test's runtime has one thread.
    let first = streams.read(read(&stream, 0, 10));
    tokio::pin!(first);
    tokio::select! {
        biased;
        _ = &mut first => panic!("the stream has nothing to read yet"),
        () = std::future::ready(()) => {}
    }
    let queued = waiting(&streams, read(&stream, 0, 10).queued()).await;

    writer.finish();
    let first = answered(first.await.unwrap());
    let kept_for_the_queued_read = streams.is_open(&stream);
    queued.abort();
    let _ = queued.await;

    assert_eq!(first, (Vec::new(), Some(HostStreamEnd::Done)));
    assert!(kept_for_the_queued_read);
    assert!(!streams.is_open(&stream));
}

// Covers: an ended stream kept for the read queued behind the one that
// answered its end closes once that read is refused, as for an `offset`
// past the stream, so it does not hold one of the connection's
// HOST_STREAM_LIMIT places.
// Owner: protocol host streams.
#[tokio::test]
async fn an_ended_stream_whose_last_queued_read_was_refused_closes() {
    let streams = HostStreams::default();
    let writer = streams.open(StreamPacing::Bulk).unwrap();
    let stream = writer.id().clone();
    let first = waiting(&streams, read(&stream, 0, 10)).await;
    let past = waiting(&streams, read(&stream, 5, 10).queued()).await;

    writer.finish();
    let first = answered_at(first).await;
    let past = past.await.unwrap().unwrap_err();

    assert_eq!(first, (Vec::new(), Some(HostStreamEnd::Done), Some(0)));
    assert_eq!(code(&past), Some(ErrorCode::InvalidParams));
    assert!(!streams.is_open(&stream));
}

// Covers: closing during the final fetch must not consume the ending or
// let the host throw away bytes the client can still reattach to read.
// Owner: protocol replay stream completion.
#[tokio::test]
async fn closing_during_the_final_fetch_keeps_the_ending_unread() {
    let streams = HostStreams::default();
    let caller = crate::Caller::with_streams(
        crate::ConnectionId::next(),
        crate::ClientInfo {
            name: "test".into(),
            version: "0".into(),
        },
        streams.clone(),
    );
    let (stream, closed) = caller
        .open_replay_stream(0, Arc::default(), move |at, _| {
            streams.leave();
            Some((at, vec![42], Some(HostStreamEnd::exited(0))))
        })
        .unwrap();
    let response = caller.read_stream(read(&stream, 0, 1)).await.unwrap();
    assert_eq!(
        answered(response),
        (Vec::new(), Some(HostStreamEnd::Closed))
    );
    assert!(!closed.await);
}
