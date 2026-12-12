use super::*;
use pretty_assertions::assert_eq;
use rho_protocol::LimitsSectionId;

// Covers: concurrent callers cannot trigger duplicate probes or see another
// login's response. A later partial result cannot displace the last good one.
// Owner: per-source daemon cache.
#[tokio::test]
async fn overlapping_refreshes_and_stale_fallback_are_bound_to_the_login() {
    let slot = Slot::default();
    let first = Binding::Credentials([1; 32]);
    let other = Binding::Credentials([2; 32]);
    let mut row = LimitsSection::new(LimitsSectionId::new("test".into()), "Test".into());
    row.sample = Some(LimitsSample::new(LimitsOrigin::Live, 10, vec![]));
    let (go, wait) = tokio::sync::oneshot::channel();
    let start = slot.refresh(first, async {
        wait.await.unwrap();
        Some(row.clone())
    });
    let join = async {
        assert!(slot.refresh(other, async { panic!("busy") }).await.is_err());
        go.send(()).unwrap();
        slot.refresh(first, async { panic!("second probe") }).await
    };
    let (a, b) = tokio::join!(biased; start, join);
    assert_eq!(a.unwrap(), b.unwrap());
    let mut sample = row.sample.unwrap();
    slot.remember(first, &sample);
    sample.partial = true;
    sample.at_unix = 20;
    slot.remember(first, &sample);
    assert_eq!(slot.last(other), None);
    assert_eq!(
        slot.last(first),
        Some(LimitsSample::new(LimitsOrigin::Cached, 10, vec![]))
    );
}
