//! What a person holds down in a real chrome-headless-shell, with a frame in
//! the page's process and in its own. Set
//! `RHO_BROWSER_EXECUTABLE` to one and run with
//! `cargo test -p rho-coding-agent --lib tools::browser::tabs::holding -- --ignored`.

use super::super::CALL_LIMIT;
use super::*;
use crate::browser::drive::PersonTabs;
use crate::tools::browser::recipient::live_tests::{
    click, type_text, Fixture, FrameOf, FRAME_HOST, PAGE_HOST,
};
use crate::tools::browser::schema::Action;
use pretty_assertions::assert_eq;
use rho_browser::cdp::EventKind;
use rho_protocol::{
    BrowserInput, BrowserKeyAction, BrowserModifiers, BrowserMouseAction, BrowserMouseButton,
    ConnectionId,
};
use std::sync::Arc;

fn mouse(action: BrowserMouseAction, x: f64, y: f64) -> BrowserInput {
    let button = (action != BrowserMouseAction::Moved).then_some(BrowserMouseButton::Left);
    BrowserInput::Mouse {
        action,
        x,
        y,
        button,
        clicks: u32::from(button.is_some()),
        modifiers: BrowserModifiers::NONE,
    }
}

fn space() -> BrowserInput {
    BrowserInput::Key {
        action: BrowserKeyAction::Down,
        key: " ".into(),
        code: Some("Space".into()),
        text: Some(" ".into()),
        modifiers: BrowserModifiers::NONE,
    }
}

/// `/holds`, once its frame hears of the pointer.
async fn holds(frame: FrameOf) -> Fixture {
    let fixture = Fixture::with(frame, "/holds").await;
    fixture.hears(170.0, 150.0).await;
    fixture
}

/// Lets the person at `connection` drive the fixture's tab.
async fn take_over(fixture: &Fixture, connection: u64) {
    let connection = ConnectionId::new(connection);
    let browser = fixture.tabs.browser();
    browser.take_over(connection, None).await.unwrap();
    // A person acts only on tabs their client shows.
    fixture.tabs.hold_now().await.unwrap().show_tabs().await;
}

async fn does(fixture: &Fixture, inputs: impl IntoIterator<Item = BrowserInput>) {
    let turn = fixture.tabs.browser().takeovers();
    for input in inputs {
        let sent = fixture.tabs.input("tab-1".into(), input, turn);
        sent.await.unwrap();
    }
}

/// The agent, whose turn it is, moves the pointer.
async fn agent_moves(fixture: &Fixture, x: f64, y: f64) {
    let moved = DispatchMouseEvent {
        kind: MouseEventKind::Moved,
        x,
        y,
        button: None,
        click_count: None,
        modifiers: Modifiers::NONE,
        delta_x: None,
        delta_y: None,
    };
    let mut held = fixture.tabs.hold().await.unwrap();
    held.tabs.get(None).unwrap().call(&moved).await.unwrap();
}

/// The titles of the page and its frame, which say what they heard of the
/// mouse and the keyboard.
async fn titles(fixture: &Fixture) -> [String; 2] {
    let mut held = fixture.tabs.hold_now().await.unwrap();
    let tab = held.tabs.get(None).unwrap().tab();
    let mut titles = Vec::new();
    for frame in tab.frames(CALL_LIMIT).await.unwrap().frames {
        let title = frame.evaluate("document.title").await.unwrap();
        titles.push(title.as_str().unwrap().to_owned());
    }
    titles.try_into().expect("a page with one frame")
}

async fn told(fixture: &Fixture) -> String {
    let [_, frame] = titles(fixture).await;
    frame
}

/// `/holds` with a frame of another site, and a person driving.
async fn person() -> (Fixture, Arc<dyn PersonTabs>) {
    person_with(FrameOf::AnotherSite).await
}

async fn person_with(frame: FrameOf) -> (Fixture, Arc<dyn PersonTabs>) {
    let fixture = holds(frame).await;
    let person: Arc<dyn PersonTabs> = fixture.tabs.clone();
    fixture.tabs.browser().drive_with(Arc::downgrade(&person));
    take_over(&fixture, 1).await;
    (fixture, person)
}

/// The person presses at `from` and moves to `to`, far enough at first for a
/// drag and drop to begin.
async fn drags(fixture: &Fixture, from: (f64, f64), to: (f64, f64)) {
    does(
        fixture,
        [mouse(BrowserMouseAction::Pressed, from.0, from.1)],
    )
    .await;
    let step = |part: f64| {
        let along = |from: f64, to: f64| from + (to - from) * part;
        mouse(
            BrowserMouseAction::Moved,
            along(from.0, to.0),
            along(from.1, to.1),
        )
    };
    does(fixture, [0.05, 0.1, 0.5, 1.0, 1.0].map(step)).await;
}

// Covers: a person's drag that leaves another origin's frame goes on and ends in
// that frame, at the place in it, though the page draws it at half its size;
// and a drag and drop of the browser's own still drops there. Otherwise a
// slider or a map in it follows the pointer for good, or nothing can be
// dropped.
// Owner: person driving the session's tabs
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_drag_out_of_a_frame_ends_in_it() {
    use BrowserMouseAction::{Moved, Pressed, Released};
    for frame_of in [FrameOf::PagesSite, FrameOf::AnotherSite] {
        let fixture = holds(frame_of).await;
        let person: Arc<dyn PersonTabs> = fixture.tabs.clone();
        fixture.tabs.browser().drive_with(Arc::downgrade(&person));
        take_over(&fixture, 1).await;
        let start = told(&fixture).await;
        does(&fixture, [mouse(Pressed, 150.0, 150.0)]).await;
        // A frame that takes too long to say where the pointer is misses a move.
        let moves = async {
            while !told(&fixture).await.contains("mousemove 800,600") {
                does(&fixture, [mouse(Moved, 500.0, 400.0)]).await;
            }
        };
        let moves = tokio::time::timeout(CALL_LIMIT, moves).await;
        moves.expect("the frame hears of the pointer outside it");
        does(&fixture, [mouse(Released, 500.0, 400.0)]).await;
        let out = told(&fixture).await;
        let out = &out[start.len()..];
        let flick = [
            mouse(Pressed, 150.0, 210.0),
            mouse(Moved, 150.0, 235.0),
            mouse(Moved, 151.0, 235.0),
            mouse(Released, 151.0, 235.0),
        ];
        does(&fixture, flick).await;
        let dropped = told(&fixture).await;
        assert_eq!(
            (
                out.starts_with("mousedown 100,100;"),
                out.ends_with("mousemove 800,600;mouseup 800,600;"),
                dropped.matches("dropped").count()
            ),
            (true, true, 1),
            "{frame_of:?}, {dropped}"
        );
        fixture.browsers.close().await;
    }
}

// Covers: a frame in a process of its own that is busy after a press still gets
// the click, and the end of a drag that left it. Otherwise a button that starts
// work does nothing, or a map that draws a lot follows the pointer for good.
// Owner: person driving the session's tabs
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_busy_frame_gets_a_click_and_the_end_of_a_drag() {
    use BrowserMouseAction::{Moved, Pressed, Released};
    let fixture = holds(FrameOf::AnotherSite).await;
    let person: Arc<dyn PersonTabs> = fixture.tabs.clone();
    fixture.tabs.browser().drive_with(Arc::downgrade(&person));
    take_over(&fixture, 1).await;
    let click = [Pressed, Released].map(|action| mouse(action, 250.0, 170.0));
    does(&fixture, click).await;
    let drag = [
        mouse(Pressed, 250.0, 170.0),
        mouse(Moved, 500.0, 400.0),
        mouse(Released, 500.0, 400.0),
    ];
    does(&fixture, drag).await;
    let told = told(&fixture).await;
    assert_eq!(
        (
            told.matches("worked").count(),
            told.ends_with("mouseup 800,600;")
        ),
        (1, true),
        "{told}"
    );
    fixture.browsers.close().await;
}

// Covers: a person's button goes up in the tab it went down in, though their
// client sends the release to another, as when the press opened a tab. Otherwise
// their plain moves in the first tab drag from then on.
// Owner: person driving the session's tabs
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_release_in_another_tab_ends_the_drag() {
    use BrowserMouseAction::{Moved, Pressed, Released};
    let fixture = holds(FrameOf::AnotherSite).await;
    let person: Arc<dyn PersonTabs> = fixture.tabs.clone();
    fixture.tabs.browser().drive_with(Arc::downgrade(&person));
    take_over(&fixture, 1).await;
    does(&fixture, [mouse(Pressed, 150.0, 150.0)]).await;
    let mut held = fixture.tabs.hold_now().await.unwrap();
    let context = Arc::clone(&held.context);
    let other = held.tabs.open(&context).await.unwrap().id.clone();
    held.show_tabs().await;
    drop(held);
    let turn = fixture.tabs.browser().takeovers();
    let released = mouse(Released, 20.0, 20.0);
    fixture.tabs.input(other, released, turn).await.unwrap();
    does(&fixture, [mouse(Moved, 160.0, 150.0)]).await;
    let mut held = fixture.tabs.hold_now().await.unwrap();
    held.tabs.switch("tab-1").unwrap();
    drop(held);
    let told = told(&fixture).await;
    assert!(
        told.contains("mouseup") && told.ends_with("pointer 120,100;"),
        "{told}"
    );
    fixture.browsers.close().await;
}

// Covers: the mouse button and the key a person holds as their turn ends, in
// any way, are released once, before the next driver's first input, and press
// nothing: a click on a button, or a space on it, needs the release there.
// Otherwise the page goes on with their drag under the agent's hands, or does
// what they never chose.
// Owner: person driving the session's tabs
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn what_a_person_holds_ends_with_their_turn_and_presses_nothing() {
    use BrowserMouseAction::{Moved, Pressed, Released};
    for (frame_of, end) in [
        (FrameOf::PagesSite, "hands back"),
        (FrameOf::AnotherSite, "hands back"),
        (FrameOf::AnotherSite, "leaves"),
        (FrameOf::AnotherSite, "is taken over"),
    ] {
        let fixture = holds(frame_of).await;
        let browser = fixture.tabs.browser();
        let person: Arc<dyn PersonTabs> = fixture.tabs.clone();
        browser.drive_with(Arc::downgrade(&person));
        take_over(&fixture, 1).await;
        // A click gives the button the focus.
        let click = [Pressed, Released].map(|action| mouse(action, 150.0, 110.0));
        does(&fixture, click).await;
        does(&fixture, [space(), mouse(Pressed, 150.0, 110.0)]).await;
        let before = told(&fixture).await;
        match end {
            "leaves" => browser.connection_left(ConnectionId::new(1)),
            "is taken over" => {
                browser.take_over(ConnectionId::new(2), None).await.unwrap();
            }
            _ => browser.hand_back(),
        }
        if end == "is taken over" {
            does(&fixture, [mouse(Moved, 160.0, 150.0)]).await;
        } else {
            agent_moves(&fixture, 160.0, 150.0).await;
        }
        let after = told(&fixture).await;
        let mut ended: Vec<_> = after[before.len()..].split_terminator(';').collect();
        // The mouse and the keyboard come in either order, both ahead of the
        // next driver's move.
        let releases = ended.len().min(2);
        // The page's viewport ends at -200 of a frame in its process.
        let outside = match frame_of {
            FrameOf::AnotherSite => "mouseup -1,-1",
            FrameOf::PagesOrigin | FrameOf::PagesSite => "mouseup -202,-202",
        };
        ended[..releases].sort_unstable();
        assert_eq!(
            (before.matches("pressed").count(), ended),
            (1, vec!["keyup Space", outside, "pointer 120,100"]),
            "{frame_of:?}, {end}"
        );
        fixture.browsers.close().await;
    }
}

// Covers: a drag and drop of the browser's own that a turn ends over another
// process's frame than it began in drops nothing, and the document it began in
// still hears of the mouse. Otherwise the agent's clicks there do nothing until
// the page loads again.
// Owner: person driving the session's tabs
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_drag_and_drop_that_a_turn_ends_leaves_no_document_deaf() {
    // From the frame out to the page, and from the page to the frame's target.
    for (from, to) in [
        ((150.0, 210.0), (500.0, 400.0)),
        ((40.0, 20.0), (150.0, 235.0)),
    ] {
        let (fixture, _person) = person().await;
        drags(&fixture, from, to).await;
        fixture.tabs.browser().hand_back();
        agent_moves(&fixture, 600.0, 500.0).await;
        let before = titles(&fixture).await;
        agent_moves(&fixture, 160.0, 150.0).await;
        agent_moves(&fixture, 610.0, 510.0).await;
        let [page, frame] = titles(&fixture).await;
        let ended = frame.contains("ended") || page.parse::<u32>().unwrap() >= 1000;
        assert_eq!(
            (
                ended,
                page != before[0],
                frame != before[1],
                frame.contains("dropped")
            ),
            (true, true, true, false),
            "from {from:?}: {before:?}, then {page}, {frame}"
        );
        fixture.browsers.close().await;
    }
}

// Covers: what a person drags out of the page and lets go over a frame is dropped
// there only if the frame is of the page's origin. Either way the page hears once
// that it ended, and of the mouse again. Otherwise a site reads what a person
// moved about in another, the page undoes a move that was made, or it ignores
// every click until it loads again.
// Owner: person driving the session's tabs
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_drop_reaches_the_pages_origin_alone_and_ends_the_drag_once() {
    use BrowserMouseAction::{Moved, Released};
    for (frame_of, drops) in [(FrameOf::PagesOrigin, 1), (FrameOf::AnotherSite, 0)] {
        let (fixture, _person) = person_with(frame_of).await;
        let target = (150.0, 235.0);
        drags(&fixture, (40.0, 20.0), target).await;
        does(&fixture, [mouse(Released, target.0, target.1)]).await;
        let [page, frame] = titles(&fixture).await;
        does(&fixture, [mouse(Moved, 600.0, 500.0)]).await;
        let [after, _] = titles(&fixture).await;
        let [page, after] = [page, after].map(|title| title.parse::<u32>().unwrap());
        assert_eq!(
            (page / 1000, after > page, frame.matches("dropped").count()),
            (1, true, drops),
            "{frame_of:?}: {page}, then {after}, {frame}"
        );
        fixture.browsers.close().await;
    }
}

/// The fixture's tab.
async fn tab(fixture: &Fixture) -> Tab {
    let mut held = fixture.tabs.hold_now().await.unwrap();
    held.tabs.get(None).unwrap().tab().clone()
}

/// Waits until the browser told of a drag and drop.
async fn begun(mut events: EventStream) {
    let told = async { while events.recv().await.unwrap().method != DragIntercepted::METHOD {} };
    let told = tokio::time::timeout(CALL_LIMIT, told).await;
    told.expect("the browser tells of the drag");
}

// Covers: what a person drags in a frame, or in the page, that shows another
// document by the time they let go is not dropped on that one, whether rho had
// seen the drag before it came or not, and the browser goes on. Otherwise a
// frame that leaves for another origin in mid-drag hands it what was dragged, or
// every session loses its tabs.
// Owner: person driving the session's tabs
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn nothing_is_dropped_on_a_document_that_came_in_mid_drag() {
    use BrowserMouseAction::{Moved, Pressed, Released};
    let frame = (
        (150.0, 210.0),
        "(frame => { frame.src = frame.src })(document.querySelector('iframe'))",
        (150.0, 235.0),
    );
    // The frame's document in the page's place.
    let page = (
        (40.0, 20.0),
        "location = document.querySelector('iframe').src",
        (150.0, 270.0),
    );
    for ((from, leaves, target), seen) in
        [(frame, true), (frame, false), (page, true), (page, false)]
    {
        let (fixture, _person) = person().await;
        let tab = tab(&fixture).await;
        let events = tab.page().events();
        does(&fixture, [mouse(Pressed, from.0, from.1)]).await;
        let moves = [5.0, 10.0, 20.0].map(|step| (from.0 + step, from.1));
        for (x, y) in moves {
            if seen {
                does(&fixture, [mouse(Moved, x, y)]).await;
            } else {
                let moved = DispatchMouseEvent {
                    kind: MouseEventKind::Moved,
                    x,
                    y,
                    button: Some(MouseButton::Left),
                    click_count: None,
                    modifiers: Modifiers::NONE,
                    delta_x: None,
                    delta_y: None,
                };
                tab.page().call(&moved).await.unwrap();
            }
        }
        begun(events).await;
        if seen {
            does(&fixture, [mouse(Moved, from.0 + 21.0, from.1)]).await;
        }
        let shown = async || {
            let frames = tab.frames(CALL_LIMIT).await.unwrap().frames;
            frames.into_iter().last().unwrap()
        };
        let before = shown().await;
        let around = tab.page_frame().await.unwrap();
        // Fails if the page is gone before it can answer.
        let _ = around.evaluate(leaves).await;
        // The browser drops input to a document that has not painted yet.
        let hears = async {
            for step in 0.. {
                let now = shown().await;
                let title = now.evaluate("document.title").await;
                if now.document != before.document
                    && title
                        .is_ok_and(|title| title.as_str().is_some_and(|it| it.contains("pointer")))
                {
                    break;
                }
                let moved = DispatchMouseEvent {
                    kind: MouseEventKind::Moved,
                    x: target.0 + f64::from(step % 2),
                    y: target.1,
                    button: None,
                    click_count: None,
                    modifiers: Modifiers::NONE,
                    delta_x: None,
                    delta_y: None,
                };
                tab.page().call(&moved).await.unwrap();
            }
        };
        let hears = tokio::time::timeout(CALL_LIMIT, hears).await;
        hears.expect("the new document hears of the pointer");
        let ends = [Moved, Released].map(|action| mouse(action, target.0, target.1));
        does(&fixture, ends).await;
        let title = shown().await.evaluate("document.title").await.unwrap();
        assert!(
            !title.as_str().unwrap().contains("dropped"),
            "from {from:?}, seen: {seen}, {title}"
        );
        fixture.browsers.close().await;
    }
}

// Covers: a drag that began in another frame than rho took the press for, as when
// the page moves one under the pointer, is over at once: that frame hears of its
// end, and of the mouse again. Otherwise the page is handed what was dragged in a
// frame of another site, which stays deaf.
// Owner: person driving the session's tabs
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_drag_that_began_in_another_frame_is_not_carried_on() {
    use BrowserMouseAction::{Moved, Pressed};
    let (fixture, _person) = person().await;
    let tab = tab(&fixture).await;
    let events = tab.page().events();
    does(&fixture, [mouse(Pressed, 150.0, 210.0)]).await;
    let mut held = fixture.tabs.hold_now().await.unwrap();
    // What rho takes it for if the frame came there after it looked.
    let source = Source {
        path: tab.frame_at(40.0, 20.0).await.unwrap(),
        last: (150.0, 210.0),
        notes: true,
    };
    held.tabs.get(None).unwrap().holding.presses[0].source = Some(source);
    drop(held);
    let steps = [5.0, 10.0, 20.0].map(|step| mouse(Moved, 150.0 + step, 210.0));
    does(&fixture, steps).await;
    begun(events).await;
    does(&fixture, [mouse(Moved, 175.0, 210.0)]).await;
    let before = told(&fixture).await;
    does(&fixture, [mouse(Moved, 160.0, 150.0)]).await;
    let after = told(&fixture).await;
    assert_eq!(
        (before.matches("ended").count(), after.len() > before.len()),
        (1, true),
        "{before}, then {after}"
    );
    fixture.browsers.close().await;
}

// Covers: select all in a field of another origin's frame selects its text, for a
// person and for the agent, though the key goes to the page and the frame may run
// in a process of its own. Otherwise what they type next is added to the old text.
// Owner: person driving the session's tabs
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn select_all_reaches_a_field_in_a_frame() {
    use BrowserMouseAction::{Pressed, Released};
    let chord = keys::sequence(keys::SELECT_ALL).unwrap().remove(0);
    let modifiers = match chord.modifiers {
        Modifiers::META => BrowserModifiers::NONE.with_meta(),
        _ => BrowserModifiers::NONE.with_ctrl(),
    };
    let select_all = [BrowserKeyAction::Down, BrowserKeyAction::Up].map(|action| {
        let (key, code) = (chord.key.key.clone(), chord.key.code.map(str::to_owned));
        BrowserInput::Key {
            action,
            key,
            code,
            text: None,
            modifiers,
        }
    });
    let text = |text: &str| BrowserInput::Text { text: text.into() };
    for (frame_of, is_apart) in [(FrameOf::PagesSite, false), (FrameOf::AnotherSite, true)] {
        let fixture = Fixture::with(frame_of, "/").await;
        fixture.hears(50.0, 120.0).await;
        let tab = tab(&fixture).await;
        let frame = tab.frame_at(50.0, 120.0).await.unwrap();
        let apart = frame.frame().session().session_id() != tab.page().session_id();
        let person: Arc<dyn PersonTabs> = fixture.tabs.clone();
        fixture.tabs.browser().drive_with(Arc::downgrade(&person));
        take_over(&fixture, 1).await;
        does(
            &fixture,
            [Pressed, Released].map(|it| mouse(it, 50.0, 120.0)),
        )
        .await;
        does(&fixture, [text("old")]).await;
        does(&fixture, select_all.clone()).await;
        does(&fixture, [text("person")]).await;
        fixture.tabs.browser().hand_back();
        let by_person = fixture.fields().await;
        let key = (Action::Key, serde_json::json!({ "text": keys::SELECT_ALL }));
        let calls = [click(50, 120), key, type_text("agent")];
        let (failures, _) = fixture.call(&[PAGE_HOST, FRAME_HOST], &calls).await;
        let by_agent = fixture.fields().await;
        let holds = |text: &str| [String::new(), text.to_owned()];
        assert_eq!(
            (apart, by_person, failures, by_agent),
            (is_apart, holds("person"), vec![None; 3], holds("agent")),
            "{frame_of:?}"
        );
        fixture.browsers.close().await;
    }
}
