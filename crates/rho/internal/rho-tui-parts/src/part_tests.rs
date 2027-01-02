use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Suggestions,
    Attachments,
    Input,
}

fn rows_in(height: u16, wants: [usize; 3]) -> Vec<u16> {
    let view: Part<Slot, ()> = Part::Box {
        child: Box::new(Part::Column(vec![
            Part::Slot(Slot::Suggestions),
            Part::Slot(Slot::Attachments),
            Part::Slot(Slot::Input),
        ])),
        spots: Spots {
            top_left: Vec::new(),
            top_right: Vec::new(),
        },
    };
    let measured = view.measure(&|slot| match slot {
        Slot::Suggestions => (wants[0], Fit::Rigid),
        Slot::Attachments => (wants[1], Fit::First),
        Slot::Input => (wants[2], Fit::Scrolls),
    });
    let area = Rect::new(3, 5, 40, height);
    let placed = measured.place(area);
    let mut y = area.y;
    for (_, rect) in &placed {
        assert_eq!((rect.x, rect.y, rect.width), (area.x, y, area.width));
        y = rect.bottom();
    }
    placed.iter().map(|(_, rect)| rect.height).collect()
}

// Covers: in a low window the line being typed disappears before what is
// around it, or the parts overlap.
// Owner: parts layout
#[test]
fn what_is_around_the_input_gives_way_before_it() {
    // Upper rule, suggestions, attachments, input, lower rule.
    for (height, rows) in [
        (12, [1, 3, 2, 4, 1]),
        (11, [1, 3, 2, 4, 1]),
        (10, [1, 3, 1, 4, 1]),
        (7, [1, 3, 0, 2, 1]),
        (6, [1, 3, 0, 1, 1]),
        (5, [0, 3, 0, 1, 1]),
        (3, [0, 1, 0, 1, 1]),
        (2, [0, 0, 0, 1, 1]),
        (1, [0, 0, 0, 1, 0]),
        (0, [0, 0, 0, 0, 0]),
    ] {
        assert_eq!(rows_in(height, [3, 2, 4]), rows, "height {height}");
    }
    assert_eq!(
        rows_in(5, [0, 0, 0]),
        [0, 0, 0, 1],
        "one rule around nothing"
    );
}
