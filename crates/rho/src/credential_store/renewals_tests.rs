use super::*;
use tokio::time::Instant;

// Covers: a blocked save must not add another grace period after provider work.
// Owner: the process shutdown deadline.
#[tokio::test(start_paused = true)]
async fn renewal_shutdown_shares_one_deadline() {
    let stopping = watch::Sender::new(false);
    let start = Instant::now();
    drain(&stopping, async {}).await.unwrap();
    assert_eq!(start.elapsed(), Duration::ZERO);

    let _saving = stopping.subscribe();
    assert!(drain(&stopping, tokio::time::sleep(GRACE / 2))
        .await
        .is_err());
    assert_eq!(start.elapsed(), GRACE);
}
