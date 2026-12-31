use std::cell::Cell;

use pretty_assertions::assert_eq;

use super::{catch, terminal_hook};

thread_local! {
    // Counted per thread: the hook is process-wide, and other tests panic too.
    static RESTORED: Cell<usize> = const { Cell::new(0) };
    static REPORTED: Cell<usize> = const { Cell::new(0) };
}

/// How often the hook restored the terminal and reported, since last asked.
fn restored_and_reported() -> (usize, usize) {
    (RESTORED.take(), REPORTED.take())
}

// Covers: a panic the TUI recovers from must not reset the terminal it still
// draws on, and any other panic must reset it and be reported.
// Owner: the terminal's panic hook
#[test]
fn only_an_unhandled_panic_restores_the_terminal() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(terminal_hook(
        || RESTORED.set(RESTORED.get() + 1),
        Box::new(move |info| {
            REPORTED.set(REPORTED.get() + 1);
            default_hook(info);
        }),
    ));

    assert_eq!(catch(|| 7), Some(7));
    assert_eq!(catch(|| -> u8 { panic!("handled") }), None);
    assert_eq!(restored_and_reported(), (0, 0));

    // An inner `catch` that ends leaves the outer one in charge.
    let nested = catch(|| {
        catch(|| panic!("inner"));
        panic!("outer")
    });
    assert_eq!(nested, None::<()>);
    assert_eq!(restored_and_reported(), (0, 0));

    // Plain `catch_unwind`, as tokio uses for its tasks: no one handles it.
    let unhandled = std::panic::catch_unwind(|| panic!("unhandled"));
    assert!(unhandled.is_err());
    assert_eq!(restored_and_reported(), (1, 1));
}
