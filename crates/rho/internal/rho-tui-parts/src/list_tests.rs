use super::List;

// Covers: an item's last row reads as part of the next item, or a dense list
// of single rows takes twice its height.
// Owner: list layout
#[test]
fn only_items_of_several_rows_stand_apart() {
    // Space asked for above each item and its rows, then where it starts.
    for (items, starts) in [
        (vec![(0, 1), (0, 1), (0, 1)], [0, 1, 2]),
        (vec![(0, 2), (0, 3), (0, 1)], [0, 3, 7]),
        (vec![(0, 1), (0, 2), (2, 2)], [0, 2, 6]),
    ] {
        let mut list = List::default();
        for (above, rows) in &items {
            list.measure(*above, *rows);
        }
        assert_eq!([0, 1, 2].map(|at| list.start(at)), starts, "{items:?}");
    }
}
