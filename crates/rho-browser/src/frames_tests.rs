use super::*;
use pretty_assertions::assert_eq;

// Covers: a click in a frame that the page scales, turns or tilts is looked
// up at the place in the frame it lands on; a wrong place could name another
// frame, whose site the policy is then not asked about.
// Owner: rho-browser frames
#[test]
fn a_point_in_a_drawn_frame_maps_to_its_place_in_the_frame() {
    let cases = [
        (
            "plain",
            [10.0, 20.0, 210.0, 20.0, 210.0, 120.0, 10.0, 120.0],
            (60.0, 95.0),
            Some((250, 750)),
        ),
        // Turned a quarter clockwise: right in the frame is down on the page.
        (
            "turned",
            [100.0, 0.0, 100.0, 200.0, 0.0, 200.0, 0.0, 0.0],
            (25.0, 50.0),
            Some((250, 750)),
        ),
        // The left edge is twice as far away as the right one, so the middle
        // of the frame, where its diagonals cross, is left of the middle.
        (
            "tilted",
            [0.0, 50.0, 300.0, 0.0, 300.0, 200.0, 0.0, 150.0],
            (100.0, 100.0),
            Some((500, 500)),
        ),
        (
            "outside",
            [10.0, 20.0, 210.0, 20.0, 210.0, 120.0, 10.0, 120.0],
            (0.0, 20.0),
            Some((-50, 0)),
        ),
        (
            "no area",
            [10.0, 20.0, 10.0, 20.0, 10.0, 120.0, 10.0, 120.0],
            (10.0, 60.0),
            None,
        ),
    ];
    let thousandths = |part: f64| (part * 1000.0).round() as i64;
    let found: Vec<_> = cases
        .iter()
        .map(|(name, quad, (x, y), _)| {
            let place = share(quad, *x, *y);
            (
                *name,
                place.map(|(right, down)| (thousandths(right), thousandths(down))),
            )
        })
        .collect();
    let expected: Vec<_> = cases
        .iter()
        .map(|(name, _, _, place)| (*name, *place))
        .collect();
    assert_eq!(found, expected);
}
