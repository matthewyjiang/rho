use super::super::{lock, Browsers, SessionBrowser};
use crate::browser::config::BrowserConfig;
use crate::browser::drive::{PersonTabs, Refused};
use crate::browser::view::ViewTab;
use crate::browser::watch::Pointer;
use futures_util::future::BoxFuture;
use pretty_assertions::assert_eq;
use rho_browser::cdp::TargetId;
use rho_protocol::{
    BrowserCursor, BrowserDestination, BrowserInput, BrowserKeyAction, BrowserModifiers,
    BrowserMouseAction, BrowserMouseButton, BrowserTabAction, ConnectionId,
};
use rho_sdk::SessionId;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, Semaphore};

/// Tabs that record the input they get, each held at dispatch until the
/// test lets one through, as a browser busy drawing holds a move.
struct Gated {
    got: Mutex<Vec<String>>,
    dispatching: Notify,
    gate: Semaphore,
    /// Held by an agent's call that holds the tabs.
    tabs: tokio::sync::Mutex<()>,
}

impl Gated {
    fn closed() -> Self {
        Self {
            got: Mutex::default(),
            dispatching: Notify::new(),
            gate: Semaphore::new(0),
            tabs: tokio::sync::Mutex::default(),
        }
    }
}

/// `future`, failing the test past a generous bound rather than hanging.
async fn soon<F: std::future::Future>(future: F) -> Result<F::Output, tokio::time::error::Elapsed> {
    tokio::time::timeout(Duration::from_secs(10), future).await
}

impl PersonTabs for Gated {
    fn input(
        &self,
        tab: String,
        input: BrowserInput,
        _: u64,
    ) -> BoxFuture<'_, Result<Option<BrowserCursor>, Refused>> {
        Box::pin(async move {
            self.got.lock().unwrap().push(name(&tab, &input));
            self.dispatching.notify_one();
            self.gate.acquire().await.unwrap().forget();
            Ok(Some(BrowserCursor::Pointer))
        })
    }

    fn navigate(&self, _: String, _: BrowserDestination) -> BoxFuture<'_, Result<(), Refused>> {
        Box::pin(async {
            self.got.lock().unwrap().push("navigate".to_owned());
            Ok(())
        })
    }

    fn tab(&self, _: BrowserTabAction) -> BoxFuture<'_, Result<Option<String>, Refused>> {
        Box::pin(async {
            self.got.lock().unwrap().push("tab".to_owned());
            Ok(None)
        })
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(async { self.got.lock().unwrap().push("close".to_owned()) })
    }

    fn fit(&self) -> BoxFuture<'_, ()> {
        Box::pin(async { drop(self.tabs.lock().await) })
    }

    fn follow(&self) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

fn name(tab: &str, input: &BrowserInput) -> String {
    match input {
        BrowserInput::Mouse { action, x, .. } => format!("{action:?} {x}"),
        BrowserInput::Key { action, key, .. } => format!("{action:?} {key}"),
        BrowserInput::Wheel { x, dx, dy, .. } => format!("{tab} wheel {x} by {dx},{dy}"),
        _ => "other".to_owned(),
    }
}

fn mouse(action: BrowserMouseAction, x: f64) -> BrowserInput {
    let button = (action != BrowserMouseAction::Moved).then_some(BrowserMouseButton::Left);
    BrowserInput::Mouse {
        action,
        x,
        y: 0.0,
        button,
        clicks: u32::from(button.is_some()),
        modifiers: BrowserModifiers::NONE,
    }
}

fn wheel(x: f64, dx: f64, dy: f64) -> BrowserInput {
    BrowserInput::Wheel {
        x,
        y: 0.0,
        dx,
        dy,
        modifiers: BrowserModifiers::NONE,
    }
}

/// A session browser showing tabs `tab-1` and `tab-2`, a person driving it through
/// `tabs`, whose browser never starts.
fn driven(home: &tempfile::TempDir, tabs: &Arc<dyn PersonTabs>) -> SessionBrowser {
    let config = BrowserConfig {
        executable: Some(home.path().join("no-browser")),
        ..BrowserConfig::default()
    };
    let browsers = Browsers::for_tests(home.path(), config);
    let session = Browsers::session(Some(&browsers), &SessionId::new()).unwrap();
    session.drive_with(Arc::downgrade(tabs));
    session.show(|view| {
        view.tabs = ["tab-1", "tab-2"]
            .map(|id| ViewTab {
                id: id.into(),
                target: TargetId::from(id),
                title: String::new(),
                url: String::new(),
                loading: false,
            })
            .into();
    });
    session.drive_unheld(ConnectionId::new(1));
    session
}

// Covers: a person's moves are answered at once, and only the newest of
// those that came while the tab was taking one is sent; a press that
// comes meanwhile goes after that newest move, and input after the press
// after it; a move to a tab the session lacks is refused, not merged.
// Otherwise a moving mouse queues seconds of moves ahead of a
// click, or a click lands before the move that put the pointer there.
// Owner: daemon browser service (person input)
#[tokio::test]
async fn moves_merge_and_other_input_keeps_its_place() {
    let home = tempfile::tempdir().unwrap();
    let gated = Arc::new(Gated::closed());
    let tabs: Arc<dyn PersonTabs> = gated.clone();
    let session = driven(&home, &tabs);

    let elsewhere = session
        .person_input("tab-9".into(), mouse(BrowserMouseAction::Moved, 1.0))
        .await;
    assert!(matches!(elsewhere, Err(Refused::NoTab(tab)) if tab == "tab-9"));

    // The first move goes to the tab, which holds it.
    session
        .person_input("tab-1".into(), mouse(BrowserMouseAction::Moved, 1.0))
        .await
        .unwrap();
    soon(gated.dispatching.notified())
        .await
        .expect("the first move reaches the tab");
    // More moves, answered while the tab still holds the first.
    for x in [2.0, 3.0, 4.0] {
        soon(session.person_input("tab-1".into(), mouse(BrowserMouseAction::Moved, x)))
            .await
            .expect("a move is answered without waiting for the tab")
            .unwrap();
    }
    // A click and a key, in the connection's order, behind the held move.
    let pressing = session.clone();
    let clicked = tokio::spawn(async move {
        for input in [
            mouse(BrowserMouseAction::Pressed, 4.0),
            BrowserInput::Key {
                action: BrowserKeyAction::Down,
                key: "a".into(),
                code: None,
                text: Some("a".into()),
                modifiers: BrowserModifiers::NONE,
            },
        ] {
            pressing.person_input("tab-1".into(), input).await.unwrap();
        }
    });
    // Let the press queue for the tabs behind the held move, so that it,
    // not the task sending moves, sends the waiting move. Without these
    // yields the order comes out the same, but that path goes untested.
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    gated.gate.add_permits(10);
    soon(clicked).await.expect("the click is sent").unwrap();

    assert_eq!(
        *gated.got.lock().unwrap(),
        ["Moved 1", "Moved 4", "Pressed 4", "Down a"]
    );
}

/// A session whose tab is taking a wheel event at 0 by 0,1 that the person
/// sent, so what they send next waits.
async fn scrolling(home: &tempfile::TempDir) -> (SessionBrowser, Arc<Gated>, Arc<dyn PersonTabs>) {
    let gated = Arc::new(Gated::closed());
    let tabs: Arc<dyn PersonTabs> = gated.clone();
    let session = driven(home, &tabs);
    session
        .person_input("tab-1".into(), wheel(0.0, 0.0, 1.0))
        .await
        .unwrap();
    soon(gated.dispatching.notified())
        .await
        .expect("the first wheel event reaches the tab");
    (session, gated, tabs)
}

// Covers: wheel events that come while the tab takes one reach it as one
// that scrolls as far, mouse moves between them after it; one that is not
// of the same scroll keeps its place and its own event, and so does a
// press. Otherwise scrolling queues seconds of wheel events, scrolls a
// neighbouring element, tab or the wrong way, or a click lands before the
// scroll it was aimed after.
// Owner: daemon browser service (person input)
#[tokio::test]
async fn wheel_events_of_one_scroll_add_up() {
    let zoom = BrowserInput::Wheel {
        x: 0.0,
        y: 0.0,
        dx: 0.0,
        dy: 1.0,
        modifiers: BrowserModifiers::NONE.with_ctrl(),
    };
    let moved = |x| mouse(BrowserMouseAction::Moved, x);
    let to = |tab: &'static str, input| (tab, input);
    let cases = [
        (
            "one scroll by a hand that moves the mouse",
            vec![
                to("tab-1", moved(1.0)),
                to("tab-1", wheel(1.0, 0.0, 1.25)),
                to("tab-1", moved(2.0)),
                to("tab-1", wheel(4.0, 0.5, 2.5)),
                to("tab-1", moved(3.0)),
            ],
            vec!["tab-1 wheel 1 by 0.5,3.75", "Moved 3"],
        ),
        (
            "a move before the scroll",
            vec![to("tab-1", moved(1.0)), to("tab-1", wheel(1.0, 0.0, 2.0))],
            vec!["Moved 1", "tab-1 wheel 1 by 0,2"],
        ),
        (
            "a press",
            vec![
                to("tab-1", wheel(0.0, 0.0, 2.0)),
                to("tab-1", mouse(BrowserMouseAction::Pressed, 0.0)),
            ],
            vec!["tab-1 wheel 0 by 0,2", "Pressed 0"],
        ),
        (
            "a reversal",
            vec![
                to("tab-1", wheel(0.0, 0.0, 2.0)),
                to("tab-1", wheel(0.0, 0.0, -2.0)),
            ],
            vec!["tab-1 wheel 0 by 0,2", "tab-1 wheel 0 by 0,-2"],
        ),
        (
            "a sideways reversal",
            vec![
                to("tab-1", wheel(0.0, 1.0, 2.0)),
                to("tab-1", wheel(0.0, -1.0, 2.0)),
            ],
            vec!["tab-1 wheel 0 by 1,2", "tab-1 wheel 0 by -1,2"],
        ),
        (
            "another place",
            vec![
                to("tab-1", wheel(0.0, 0.0, 2.0)),
                to("tab-1", wheel(10.0, 0.0, 2.0)),
            ],
            vec!["tab-1 wheel 0 by 0,2", "tab-1 wheel 10 by 0,2"],
        ),
        (
            "another modifier",
            vec![to("tab-1", wheel(0.0, 0.0, 2.0)), to("tab-1", zoom)],
            vec!["tab-1 wheel 0 by 0,2", "tab-1 wheel 0 by 0,1"],
        ),
        (
            "another tab",
            vec![
                to("tab-1", wheel(0.0, 0.0, 2.0)),
                to("tab-2", wheel(0.0, 0.0, 3.0)),
            ],
            vec!["tab-1 wheel 0 by 0,2", "tab-2 wheel 0 by 0,3"],
        ),
    ];
    for (case, inputs, then) in cases {
        let home = tempfile::tempdir().unwrap();
        let (session, gated, _tabs) = scrolling(&home).await;
        let (last, waiting) = inputs.split_last().unwrap();
        for (tab, input) in waiting {
            soon(session.person_input((*tab).into(), input.clone()))
                .await
                .expect("input that merges is answered without waiting for the tab")
                .unwrap();
        }
        gated.gate.add_permits(10);
        // The last may keep its place, and then waits for the tab.
        soon(session.person_input(last.0.into(), last.1.clone()))
            .await
            .expect("the last input is answered")
            .unwrap();
        drained(&session).await;

        let mut expected = vec!["tab-1 wheel 0 by 0,1"];
        expected.extend(then);
        assert_eq!(*gated.got.lock().unwrap(), expected, "{case}");
    }
}

/// What a person does right after they scrolled.
#[derive(Clone, Copy, Debug)]
enum Next {
    Navigate,
    SwitchTab,
    Close,
    HandBack,
    /// Another person takes the browser over.
    TakenOver,
}

// Covers: a wheel event that waits reaches the page before a navigation
// and a tab action, and is dropped once the person's turn ends or the
// browser closes. Otherwise it scrolls the page that loads next, or the
// page the agent works on.
// Owner: daemon browser service (person input)
#[tokio::test]
async fn a_waiting_wheel_event_never_outlasts_what_it_was_for() {
    for (next, then) in [
        (Next::Navigate, vec!["tab-1 wheel 0 by 0,2", "navigate"]),
        (Next::SwitchTab, vec!["tab-1 wheel 0 by 0,2", "tab"]),
        (Next::Close, vec!["close"]),
        (Next::HandBack, vec![]),
        (Next::TakenOver, vec![]),
    ] {
        let home = tempfile::tempdir().unwrap();
        let (session, gated, _tabs) = scrolling(&home).await;
        session
            .person_input("tab-1".into(), wheel(0.0, 0.0, 2.0))
            .await
            .unwrap();
        let tab = String::from("tab-2");
        let done = async {
            match next {
                Next::Navigate => session
                    .person_navigate("tab-1".into(), BrowserDestination::Reload)
                    .await
                    .unwrap(),
                Next::SwitchTab => {
                    let switch = BrowserTabAction::Activate { tab };
                    session.person_tab(switch).await.unwrap();
                }
                Next::Close => session.close_tabs().await.unwrap(),
                Next::HandBack => session.hand_back(),
                Next::TakenOver => session.drive_unheld(ConnectionId::new(2)),
            }
        };
        // The tab takes the first wheel event only once the action is
        // under way, or done if it waits for none.
        let taken = async {
            tokio::task::yield_now().await;
            gated.gate.add_permits(10);
        };
        soon(async { tokio::join!(biased; done, taken) })
            .await
            .expect("the action is done");
        drained(&session).await;

        let mut expected = vec!["tab-1 wheel 0 by 0,1"];
        expected.extend(then);
        assert_eq!(*gated.got.lock().unwrap(), expected, "{next:?}");
    }
}

// Covers: a wheel event the person sent while a call of the agent's still
// held the tabs is dropped if they hand the browser back before that call
// ends. Otherwise the page scrolls under the agent once its call is done.
// Owner: daemon browser service (person input)
#[tokio::test]
async fn a_wheel_event_behind_the_agents_call_goes_with_the_persons_turn() {
    let home = tempfile::tempdir().unwrap();
    let gated = Arc::new(Gated::closed());
    let tabs: Arc<dyn PersonTabs> = gated.clone();
    let session = driven(&home, &tabs);
    gated.gate.add_permits(10);

    let call = gated.tabs.lock().await;
    session
        .person_input("tab-1".into(), wheel(0.0, 0.0, 1.0))
        .await
        .unwrap();
    // The task that sends it runs until it waits for the call.
    tokio::task::yield_now().await;
    session.hand_back();
    drop(call);
    drained(&session).await;

    assert_eq!(*gated.got.lock().unwrap(), Vec::<String>::new());
}

/// Resolves once no task sends the session's waiting input.
async fn drained(session: &SessionBrowser) {
    soon(async {
        while lock(&session.input.waiting).draining {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the waiting input is sent");
}

// Covers: the page's cursor after a person's input goes to the watches of
// its tab once per change; a hand-back clears it; and one the page answers
// after the person handed the browser back, whether or not they took it
// over again since, does not show. Otherwise a watch sends the cursor
// again on every move, or the cursor of a turn that ended shows in the
// agent's or the next, which starts from none.
// Owner: daemon browser service (person input)
#[tokio::test]
async fn a_cursor_shows_once_and_only_in_the_turn_it_came_in() {
    let home = tempfile::tempdir().unwrap();
    let gated = Arc::new(Gated::closed());
    let tabs: Arc<dyn PersonTabs> = gated.clone();
    let session = driven(&home, &tabs);
    let mut pointer = session.pointer.subscribe();
    let connection = ConnectionId::new(1);
    let move_to = |x| session.person_input("tab-1".into(), mouse(BrowserMouseAction::Moved, x));

    gated.gate.add_permits(1);
    move_to(1.0).await.unwrap();
    drained(&session).await;
    let shown = pointer.borrow_and_update().clone();
    gated.gate.add_permits(1);
    move_to(2.0).await.unwrap();
    drained(&session).await;
    let shown_again = pointer.has_changed().unwrap();
    session.hand_back();
    let handed_back = pointer.borrow_and_update().clone();

    // The page answers a move's cursor after a hand-back, then after a
    // hand-back and a new takeover.
    let mut late = Vec::new();
    for retake in [false, true] {
        session.drive_unheld(connection);
        pointer.borrow_and_update();
        move_to(3.0).await.unwrap();
        soon(gated.dispatching.notified())
            .await
            .expect("the move reaches the tab");
        session.hand_back();
        if retake {
            session.drive_unheld(connection);
        }
        gated.gate.add_permits(1);
        drained(&session).await;
        late.push(pointer.borrow_and_update().clone());
    }

    let pointed = Some(Pointer {
        target: TargetId::from("tab-1"),
        cursor: BrowserCursor::Pointer,
    });
    assert_eq!(
        (shown, shown_again, handed_back, late),
        (pointed, false, None, vec![None, None])
    );
}
