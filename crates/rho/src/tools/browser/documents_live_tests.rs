//! Reading frames, and acting in them by ref, against a real
//! chrome-headless-shell, with the frames in the page's process and in their
//! own. Set `RHO_BROWSER_EXECUTABLE` to one and run with
//! `cargo test -p rho-coding-agent --lib tools::browser::documents -- --ignored`.

use super::super::reads;
use super::super::recipient::live_tests::{click, type_text, Fixture, FRAME_HOST, PAGE_HOST};
use super::super::schema::Action;
use super::super::tabs::CALL_LIMIT;
use super::super::text::READ_LIMIT;
use super::*;
use pretty_assertions::assert_eq;
use rho_sdk::tool::ToolErrorKind;
use serde_json::{json, Value};

const HOSTS: [&str; 2] = [PAGE_HOST, FRAME_HOST];

/// The page as `read_page` shows it with `filter`.
async fn read(fixture: &Fixture, filter: Filter) -> String {
    let mut held = fixture.tabs.hold().await.unwrap();
    let open = held.tabs.get(None).unwrap();
    let read = reads::read_page(open, filter, /*depth*/ 15, None, READ_LIMIT).await;
    read.unwrap().text
}

/// The ref of the last element of `role` in `text`.
fn last(text: &str, role: &str) -> String {
    let lines = text.lines().rev();
    let line = lines
        .map(str::trim_start)
        .find(|line| line.starts_with(role));
    let (_, name) = line.unwrap().rsplit_once('[').unwrap();
    name.trim_end_matches(']').to_owned()
}

fn on(action: Action, name: &str) -> (Action, Value) {
    let target = json!({ "type": "ref", "ref": name });
    let input = match action {
        Action::FormInput => json!({ "target": target, "value": "set " }),
        _ => json!({ "target": target }),
    };
    (action, input)
}

/// Waits until `expression` is true in the tab's only frame.
async fn in_frame(fixture: &Fixture, expression: &str) {
    let mut held = fixture.tabs.hold().await.unwrap();
    let tab = held.tabs.get(None).unwrap().tab();
    let holds = async {
        loop {
            let listed = tab.frames(CALL_LIMIT).await.unwrap();
            if let Some(frame) = listed.frames.get(1) {
                if frame.evaluate(expression).await == Ok(json!(true)) {
                    break;
                }
            }
        }
    };
    tokio::time::timeout(CALL_LIMIT, holds).await.unwrap();
}

// Covers: another site's frame reads the same in the page's process and in its
// own, under its element, with its origin. While it has taken the focus,
// typing goes on after a form_input there, which asks the policy about both
// sites, but not after a scroll_to, which asks about neither: otherwise a
// scroll hands a frame what is meant for the page.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_frames_field_is_read_and_set_by_ref() {
    for isolated in [false, true] {
        let fixture = Fixture::new(isolated, "/").await;
        let text = read(&fixture, Filter::All).await;
        let page = fixture.address(PAGE_HOST, "/");
        let frame = fixture.address(FRAME_HOST, "/frame");
        let origin = fixture.address(FRAME_HOST, "");
        assert_eq!(
            text.lines().skip(1).collect::<Vec<_>>(),
            [
                "textbox [ref_1]",
                &format!("Iframe from \"{origin}\" [ref_2]"),
                "  textbox [ref_3]",
            ],
            "isolated: {isolated}"
        );
        // The third character has the frame take the focus.
        fixture
            .call(&HOSTS, &[click(50, 20), type_text("abc")])
            .await;
        in_frame(&fixture, "document.hasFocus()").await;
        let field = last(&text, "textbox");
        let scrolled = [on(Action::ScrollTo, &field), type_text("no")];
        let set = [on(Action::FormInput, &field), type_text("yes")];
        let outcomes = [
            fixture.call(&HOSTS, &scrolled).await,
            fixture.call(&HOSTS, &set).await,
        ];
        let both = [page.clone(), frame];
        assert_eq!(
            outcomes,
            [
                (vec![None, Some(ToolErrorKind::Execution)], vec![page]),
                (vec![None, None], [both.clone(), both].concat()),
            ],
            "isolated: {isolated}"
        );
        let [_, field] = fixture.fields().await;
        assert_eq!(field, "set yes", "isolated: {isolated}");
        fixture.browsers.close().await;
    }
}

// Covers: a click by ref in a frame that is scrolled, scaled and turned lands
// on the element, and one that the page covers is refused, though the frame
// itself sees nothing over it; otherwise the click lands on something else.
// Owner: browser page actions, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_click_by_ref_in_a_frame_lands_on_its_element_or_fails() {
    for isolated in [false, true] {
        let mut outcomes = Vec::new();
        for (path, clicks) in [("/drawn", "1"), ("/covered", "0")] {
            let fixture = Fixture::new(isolated, path).await;
            let button = last(&read(&fixture, Filter::All).await, "button");
            let calls = [on(Action::LeftClick, &button)];
            outcomes.push(fixture.call(&HOSTS, &calls).await.0);
            in_frame(&fixture, &format!("document.title === '{clicks}'")).await;
            fixture.browsers.close().await;
        }
        assert_eq!(
            outcomes,
            [vec![None], vec![Some(ToolErrorKind::Execution)]],
            "isolated: {isolated}"
        );
    }
}

// Covers: once a frame navigates, a ref to its old document is stale, though
// the new one has a node of the same number, and the page's refs still work.
// Otherwise the agent presses a button it never saw.
// Owner: browser element refs, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_frame_that_navigates_takes_only_its_own_refs() {
    for isolated in [false, true] {
        let fixture = Fixture::new(isolated, "/").await;
        let text = read(&fixture, Filter::All).await;
        let old = last(&text, "textbox");
        let mut held = fixture.tabs.hold().await.unwrap();
        let away = "document.querySelector('iframe').src = '/field'";
        held.tabs.get(None).unwrap().evaluate(away).await.unwrap();
        drop(held);
        fixture.gone("/frame").await;
        let new = last(&read(&fixture, Filter::All).await, "textbox");
        let calls = [&old, &new, "ref_1"].map(|name| on(Action::FormInput, name));
        let (outcomes, _) = fixture.call(&HOSTS, &calls).await;
        assert_eq!(
            outcomes,
            [Some(ToolErrorKind::Execution), None, None],
            "isolated: {isolated}"
        );
        fixture.browsers.close().await;
    }
}

// Covers: a read of the viewport has what the frames in it show, and one of
// the whole page also what frames show that scrolling reaches, in an app's own
// scroller too, but neither has a frame nobody can see. Otherwise a payment
// form is missing without a word, or a hidden frame talks to the agent.
// Owner: browser page reads
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn frames_are_read_where_a_person_could_see_them() {
    let fixture = Fixture::new(/*isolated*/ false, "/places").await;
    let mut shown = Vec::new();
    for filter in [Filter::Visible, Filter::All] {
        let text = read(&fixture, filter).await;
        let buttons = text
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix("button "))
            .map(|line| line.split('"').nth(1).unwrap().to_owned());
        shown.push(buttons.collect::<Vec<_>>());
    }
    assert_eq!(
        shown,
        [
            vec!["shown", "in a popover"],
            vec![
                "scrolled past",
                "shown",
                "further down",
                "further up a log",
                "in a popover"
            ]
        ]
    );
    fixture.browsers.close().await;
}

// Covers: when the page goes to another site while it is read, the read fails
// rather than show what the old page said under the new one's address.
// Otherwise a page can speak for any site.
// Owner: browser page reads
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_page_that_navigates_mid_read_does_not_speak_for_the_next() {
    let fixture = Fixture::new(/*isolated*/ true, "/leaves").await;
    let mut held = fixture.tabs.hold().await.unwrap();
    let open = held.tabs.get(None).unwrap();
    // The hung frame keeps the read waiting long after the page is gone.
    fixture.moves.go.notify_one();
    let read = reads::read_page(open, Filter::All, /*depth*/ 15, None, READ_LIMIT).await;
    let text = read.map(|reply| reply.text).unwrap_or_default();
    let moved = fixture.address("127.0.0.3", "/moved");
    assert!(
        !(text.contains("Old page") && text.contains(&moved)),
        "{text}"
    );
    drop(held);
    fixture.browsers.close().await;
}
