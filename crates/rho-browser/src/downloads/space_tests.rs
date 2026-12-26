use super::*;
use pretty_assertions::assert_eq;

// Covers: once one user's download was cancelled for want of space, no
// other user's is until that space could be back, or half the reserve is
// gone. Otherwise one shortage ends every download, or the wait uses up the
// disk.
// Owner: browser downloads
#[tokio::test(start_paused = true)]
async fn a_cancel_spares_every_users_downloads_for_a_while() {
    const RESERVE: u64 = 100;
    let first = Space::new(RESERVE, Space::unlimited().measure);
    let second = first.clone();
    let may = |space: &Space, bytes| {
        let of = Resource::FileSystem;
        space.may_cancel(Free { bytes, of })
    };
    let half = RESERVE / 2;

    let at_once = [
        may(&first, half),
        may(&second, half),
        may(&second, half - 1),
    ];
    tokio::time::advance(BACK_WITHIN - Duration::from_millis(1)).await;
    let before = may(&first, half);
    tokio::time::advance(Duration::from_millis(1)).await;
    let after = may(&first, half);

    assert_eq!((at_once, before, after), ([true, false, true], false, true));
}
