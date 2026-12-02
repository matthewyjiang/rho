//! The page actions against a real chrome-headless-shell. Set
//! `RHO_BROWSER_EXECUTABLE` to one and run with
//! `cargo test -p rho-coding-agent --lib tools::browser::actions -- --ignored`.

use super::*;
use pretty_assertions::assert_eq;
use rho_browser::cdp::target::CreateBrowserContext;
use rho_browser::tab::Tab;
use rho_browser::{Browser, LaunchOptions};
use std::time::Duration;

const NEEDS_BROWSER: &str = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE";

/// A browser with one tab, which serves `page` at `/` and a page titled
/// `next` anywhere else.
struct Fixture {
    browser: Browser,
    _profile: tempfile::TempDir,
    open: OpenTab,
    start: String,
}

impl Fixture {
    async fn new(page: &'static str) -> Self {
        let profile = tempfile::tempdir().unwrap();
        let executable = std::env::var_os("RHO_BROWSER_EXECUTABLE").expect(NEEDS_BROWSER);
        let browser = Browser::launch(&LaunchOptions::new(executable, profile.path()))
            .await
            .expect("the browser should start");
        let connection = browser.connection();
        let context = connection
            .call(&CreateBrowserContext {})
            .await
            .unwrap()
            .browser_context_id;
        let tab = Tab::open(connection, &context, VIEWPORT).await.unwrap();
        let server = serve(page).await;
        Self {
            browser,
            _profile: profile,
            open: OpenTab::of(tab),
            start: format!("http://{server}/"),
        }
    }

    /// Loads the page afresh.
    async fn reload(&mut self) {
        self.open.load(&self.start).await.unwrap();
    }

    /// A ref to the element `selector` finds, as `read_page` would give.
    async fn refer(&mut self, selector: &str) -> String {
        let page = self.open.tab().page().clone();
        let document = page
            .call_raw("DOM.getDocument", json!({ "depth": 0 }))
            .await
            .unwrap();
        let found = page
            .call_raw(
                "DOM.querySelector",
                json!({ "nodeId": document["root"]["nodeId"], "selector": selector }),
            )
            .await
            .unwrap();
        let node = page
            .call_raw("DOM.describeNode", json!({ "nodeId": found["nodeId"] }))
            .await
            .unwrap()["node"]["backendNodeId"]
            .as_i64()
            .unwrap();
        self.open.document().await.unwrap();
        self.open.refs.name(BackendNodeId(node))
    }

    async fn read(&mut self, expression: &str) -> Value {
        self.open.evaluate(expression).await.unwrap()
    }

    async fn close(self) {
        tokio::time::timeout(Duration::from_secs(30), self.browser.close())
            .await
            .expect("the browser should close")
            .expect("the exit status");
    }
}

async fn serve(page: &'static str) -> std::net::SocketAddr {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = vec![0; 4096];
                let read = stream.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let body = match request.split_whitespace().nth(1) {
                    Some("/") => page,
                    _ => "<title>next</title>",
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    address
}

const CLICKS: &str = r##"<title>start</title>
<button id="plain" onclick="document.title = 'plain ' + event.detail + (event.shiftKey ? ' shift' : '')">plain</button>
<button id="right" oncontextmenu="document.title = 'right'; return false">right</button>
<button id="hover" onmouseover="document.title = 'hovered'">hover</button>
<a id="link" href="/next">next</a>
<span id="wrapped"><a href="#" onclick="document.title = 'inner'"><b id="bold">bold</b></a></span>
<button id="hidden" style="display: none" onclick="document.title = 'hidden'">hidden</button>
<button id="under" style="position: absolute; left: 10px; top: 220px" onclick="document.title = 'under'">under</button>
<div style="position: absolute; left: 0; top: 200px; width: 300px; height: 100px"></div>
<button style="position: absolute; left: 500px; top: 20px; width: 100px; height: 30px" onclick="document.title = 'point'">point</button>
<div style="height: 3000px"></div>
<button id="far" onclick="document.title = 'far'">far</button>"##;

// Covers: a click on a ref lands on that element, with the click count,
// button and modifiers asked for, and a hover moves over it; an element
// off screen is scrolled to first, and one inside a link clicks the link;
// a click on a covered or hidden element fails rather than landing
// elsewhere; a click by coordinate lands there; a click on a link returns
// once the next page is ready.
// Owner: browser page actions, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_click_lands_on_its_target_or_fails() {
    let mut fixture = Fixture::new(CLICKS).await;
    let left = |count| Pointer::Click {
        button: MouseButton::Left,
        count,
    };
    let cases = [
        ("#plain", left(1), Modifiers::NONE, true, "plain 1"),
        ("#plain", left(2), Modifiers::NONE, true, "plain 2"),
        ("#plain", left(1), Modifiers::SHIFT, true, "plain 1 shift"),
        (
            "#right",
            Pointer::Click {
                button: MouseButton::Right,
                count: 1,
            },
            Modifiers::NONE,
            true,
            "right",
        ),
        ("#hover", Pointer::Hover, Modifiers::NONE, true, "hovered"),
        ("#bold", left(1), Modifiers::NONE, true, "inner"),
        ("#far", left(1), Modifiers::NONE, true, "far"),
        ("#link", left(1), Modifiers::NONE, true, "next"),
        ("#under", left(1), Modifiers::NONE, false, "start"),
        ("#hidden", left(1), Modifiers::NONE, false, "start"),
    ];
    let mut outcomes = Vec::new();
    for (selector, pointer, modifiers, _, _) in &cases {
        fixture.reload().await;
        let element = fixture.refer(selector).await;
        let clicked = point(
            &mut fixture.open,
            *pointer,
            &Target::Ref(element),
            *modifiers,
        )
        .await;
        let title = fixture.read("document.title").await;
        outcomes.push((*selector, clicked.is_ok(), title));
    }
    fixture.reload().await;
    let at = Target::Point { x: 550, y: 35 };
    let clicked = point(&mut fixture.open, left(1), &at, Modifiers::NONE).await;
    outcomes.push((
        "(550, 35)",
        clicked.is_ok(),
        fixture.read("document.title").await,
    ));

    let expected: Vec<_> = cases
        .iter()
        .map(|(selector, _, _, clicked, title)| (*selector, *clicked, json!(title)))
        .chain([("(550, 35)", true, json!("point"))])
        .collect();
    assert_eq!(outcomes, expected);
    fixture.close().await;
}

const FIELDS: &str = r##"<title>start</title>
<form action="/next"><input id="field" name="q"></form>"##;

// Covers: typing enters text at the focus, a key or chord the model names
// reaches the page as a keyboard would send it, so ctrl+a selects and
// Backspace deletes, and Enter submits a form, returning
// once the next page is ready.
// Owner: browser page actions, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn typed_text_and_keys_reach_the_focused_field() {
    let mut fixture = Fixture::new(FIELDS).await;
    fixture.reload().await;
    let field = fixture.refer("#field").await;
    point(
        &mut fixture.open,
        Pointer::Click {
            button: MouseButton::Left,
            count: 1,
        },
        &Target::Ref(field),
        Modifiers::NONE,
    )
    .await
    .unwrap();
    // The field's value, or the title of the page that replaced it.
    let value = "document.querySelector('#field')?.value ?? document.title";
    let mut seen = Vec::new();
    type_text(&mut fixture.open, "héllo wörld 👋")
        .await
        .unwrap();
    seen.push(fixture.read(value).await);
    for keys in ["ctrl+a", "x", "BackSpace"] {
        let chords = keys::sequence(keys).unwrap();
        press_keys(&mut fixture.open, keys, &chords, 1)
            .await
            .unwrap();
        seen.push(fixture.read(value).await);
    }
    type_text(&mut fixture.open, "ab").await.unwrap();
    let left = keys::sequence("Left").unwrap();
    press_keys(&mut fixture.open, "Left", &left, 2)
        .await
        .unwrap();
    type_text(&mut fixture.open, "c\n").await.unwrap();
    seen.push(fixture.read(value).await);

    assert_eq!(
        seen,
        [
            json!("héllo wörld 👋"),
            json!("héllo wörld 👋"),
            json!("x"),
            json!(""),
            json!("next"),
        ]
    );
    fixture.close().await;
}

const FORM: &str = r##"<title>start</title>
<input id="text" oninput="document.title = 'input ' + this.value">
<input id="tracked">
<input id="number" type="number">
<input id="box" type="checkbox" onchange="document.title = 'box ' + this.checked">
<input id="first" type="radio" name="choice" checked>
<input id="second" type="radio" name="choice">
<select id="pick" onchange="document.title = 'pick ' + this.value">
  <option value="a">Apple</option><option value="b">Banana</option>
</select>
<textarea id="area"></textarea>
<input id="off" disabled>
<input id="locked" readonly>
<input id="file" type="file">
<div id="plain">plain</div>
<script>
  // As React does: it remembers the value it last set through the
  // element's own setter, and reports a change only when the field's value
  // differs from it.
  const tracked = document.getElementById("tracked");
  const native = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  let remembered = "";
  Object.defineProperty(tracked, "value", {
    get() { return native.get.call(this); },
    set(value) { remembered = value; native.set.call(this, value); },
  });
  tracked.addEventListener("input", () => {
    document.title = tracked.value !== remembered ? "changed" : "unchanged";
  });
</script>"##;

// Covers: form_input sets text fields, numbers, text areas, checkboxes,
// radio buttons and selects (by value or visible text) as typing or a
// click would, so the page's input and change handlers run, including a
// React-style value tracker; it refuses what it cannot set (a disabled,
// read-only or file field, a value of the wrong kind, an option that is not
// there, a radio button turned off, an element that is not a field) and
// leaves those as they were.
// Owner: browser page actions, end to end
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn form_input_sets_fields_as_a_user_would() {
    let mut fixture = Fixture::new(FORM).await;
    let state = "[document.title, ...[...document.querySelectorAll('input, select, textarea')]
        .map(el => el.type === 'checkbox' || el.type === 'radio' ? el.checked : el.value)]";
    fixture.reload().await;
    let untouched = fixture.read(state).await;
    let cases = [
        ("#text", json!("hello"), true),
        ("#tracked", json!("hello"), true),
        ("#number", json!(42), true),
        ("#number", json!("abc"), false),
        ("#box", json!(true), true),
        ("#box", json!(false), true),
        ("#box", json!("yes"), false),
        ("#second", json!(true), true),
        ("#first", json!(false), false),
        ("#pick", json!("Banana"), true),
        ("#pick", json!("b"), true),
        ("#pick", json!("Cherry"), false),
        ("#area", json!("two\nlines"), true),
        ("#off", json!("x"), false),
        ("#locked", json!("x"), false),
        ("#file", json!("x"), false),
        ("#plain", json!("x"), false),
    ];
    let mut outcomes = Vec::new();
    for (selector, value, _) in &cases {
        fixture.reload().await;
        let element = fixture.refer(selector).await;
        let set = form_input(&mut fixture.open, &element, value).await;
        outcomes.push((*selector, set.is_ok(), fixture.read(state).await));
    }

    // What each case leaves: the title and each field's value, in page
    // order, from the untouched page.
    let after = |title: &str, index: usize, value: Value| {
        let mut state = untouched.as_array().unwrap().clone();
        state[0] = json!(title);
        state[index] = value;
        Value::Array(state)
    };
    let expected = vec![
        ("#text", true, after("input hello", 1, json!("hello"))),
        ("#tracked", true, after("changed", 2, json!("hello"))),
        ("#number", true, after("start", 3, json!("42"))),
        ("#number", false, untouched.clone()),
        ("#box", true, after("box true", 4, json!(true))),
        ("#box", true, untouched.clone()),
        ("#box", false, untouched.clone()),
        ("#second", true, {
            let mut state = after("start", 6, json!(true));
            state[5] = json!(false);
            state
        }),
        ("#first", false, untouched.clone()),
        ("#pick", true, after("pick b", 7, json!("b"))),
        ("#pick", true, after("pick b", 7, json!("b"))),
        ("#pick", false, untouched.clone()),
        ("#area", true, after("start", 8, json!("two\nlines"))),
        ("#off", false, untouched.clone()),
        ("#locked", false, untouched.clone()),
        ("#file", false, untouched.clone()),
        ("#plain", false, untouched.clone()),
    ];
    assert_eq!(outcomes, expected);
    fixture.close().await;
}
