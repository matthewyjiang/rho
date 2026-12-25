//! Actions in frames, against a real chrome-headless-shell, which runs those
//! from the page's site in its process and others in their own. Set
//! `RHO_BROWSER_EXECUTABLE` to one and run with
//! `cargo test -p rho-coding-agent --lib tools::browser::recipient -- --ignored`.

use super::super::actions::live_tests::{asks, denying};
use super::super::actions::{self, Act, Pointer, Target};
use super::super::calls::{BrowserTool, Offer};
use super::super::reads;
use super::super::snapshot::Filter;
use super::super::tabs::{SessionTabs, CALL_LIMIT};
use super::super::text::READ_LIMIT;
use super::*;
use crate::browser::config::BrowserConfig;
use crate::browser::{Browsers, VIEWPORT};
use pretty_assertions::assert_eq;
use rho_browser::cdp::input::{DispatchMouseEvent, Modifiers, MouseEventKind};
use rho_browser::cdp::target::CreateBrowserContext;
use rho_browser::tab::Tab;
use rho_browser::{Browser, LaunchOptions};
use rho_sdk::model::{ContentBlock, ModelIdentity, ModelResponse, ToolCall};
use rho_sdk::provider::{ScriptedProvider, ScriptedTurn};
use rho_sdk::tool::ToolErrorKind;
use rho_sdk::{
    ApprovalDecision, ApprovalFuture, ApprovalHandler, ApprovalRequest, CapabilityOperation,
    CapabilityRequest, PolicyDecision, Rho, RhoBuilder, RunEvent, ScopedWorkspacePolicy, SessionId,
    SessionOptions, ToolCompletion, UserInput, Workspace, WorkspacePolicy,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;

pub(in super::super) const PAGE_HOST: &str = "127.0.0.1";
pub(in super::super) const FRAME_HOST: &str = "127.0.0.2";

/// A field at `(50, 20)`, and below it a frame with one at `(50, 120)`. Once
/// the page's field holds three characters, the frame takes the focus.
const PAGE: &str = r##"<body style="margin: 0">
<input id="field" style="position: absolute; left: 0; top: 0; width: 200px; height: 40px"
  oninput="if (value.length === 3) frames[0].postMessage('now', '*')">
<iframe src="http://127.0.0.2:PORT/frame"
  style="position: absolute; left: 0; top: 100px; width: 300px; height: 100px; border: 0"></iframe>"##;
const FRAME: &str = r##"<body style="margin: 0">
<input id="field" style="position: absolute; left: 0; top: 0; width: 200px; height: 40px">
<script>onmessage = () => document.getElementById('field').focus()</script>"##;

/// Replaces [`FRAME`] with one that moves to a third site once its field holds
/// three characters. Every document of that site claims the focus whatever is
/// true, and there are several, so that some script world there has the number
/// that rho's had in the frame before.
const TURNING: &str = r##"<body style="margin: 0">
<input id="field" style="position: absolute; left: 0; top: 0; width: 200px; height: 40px"
  oninput="if (value.length === 3) location = 'http://127.0.0.3:PORT/turned'">"##;
const TURNED: &str = r##"<input id="field">
<script>
Document.prototype.hasFocus = () => true;
document.getElementById('field').focus();
if (parent === top) for (let i = 0; i < 5; i++) document.body.append(Object.assign(document.createElement('iframe'), { src: '/turned' }));
</script>"##;

/// An editor at `(50, 20)` beside a frame that hangs once loaded.
const EDITOR: &str = r##"<body style="margin: 0">
<div id="field" contenteditable style="position: absolute; left: 0; top: 0; width: 200px; height: 40px"></div>
<iframe src="http://127.0.0.2:PORT/hangs" style="position: absolute; left: 0; top: 100px"></iframe>"##;
const HANGS: &str = "<script>onload = () => setTimeout(() => { for (;;); })</script>";

/// Frames 60 px high, one every 70 px, each filled by a field.
const KINDS: &str = r##"<style>body { margin: 0 } iframe { display: block; border: 0; width: 300px; height: 60px; margin-bottom: 10px }</style>
<iframe src="/field"></iframe>
<iframe src="http://127.0.0.2:PORT/field"></iframe>
<iframe src="/field" sandbox></iframe>
<iframe srcdoc="<body style='margin: 0'><input style='width: 300px; height: 50px'>"></iframe>
<iframe srcdoc="<body style='margin: 0'><input style='width: 300px; height: 50px'>" sandbox></iframe>
<iframe src="http://127.0.0.2:PORT/around-page"></iframe>
<iframe src="http://127.0.0.2:PORT/around-srcdoc"></iframe>
<iframe src="http://127.0.0.2:PORT/to-blob"></iframe>
<iframe src="http://127.0.0.2:PORT/to-blank"></iframe>
<iframe src="http://127.0.0.2:PORT/to-data"></iframe>"##;
const FIELD: &str = r##"<body style="margin: 0"><input style="width: 300px; height: 50px">"##;
const TO_BLOB: &str =
    "<script>location = URL.createObjectURL(new Blob(['<input>'], { type: 'text/html' }))</script>";
const TO_BLANK: &str = "<script>location = 'about:blank'</script>";
const TO_DATA: &str = "<script>location = 'data:text/html,<input>'</script>";
const AROUND_PAGE: &str = r##"<body style="margin: 0"><iframe src="http://127.0.0.1:PORT/field" style="border: 0; width: 300px; height: 60px"></iframe>"##;
const AROUND_SRCDOC: &str = r##"<body style="margin: 0"><iframe srcdoc="<body style='margin: 0'><input style='width: 300px; height: 50px'>" style="border: 0; width: 300px; height: 60px"></iframe>"##;

/// A frame that the page draws smaller and turned, with a button in it that
/// counts its clicks in the frame's title, below what the frame shows at first.
const DRAWN: &str = r##"<body style="margin: 0; height: 3000px">
<iframe src="http://127.0.0.2:PORT/button"
  style="position: absolute; left: 100px; top: 1500px; width: 400px; height: 300px; border: 9px solid; transform: scale(0.6) rotate(20deg)"></iframe>"##;
const COVER: &str = r##"<div id="banner" style="position: fixed; inset: 0"></div>"##;
/// Frames that show, could show after scrolling, or never do, in an app that
/// scrolls a part of its page, which is past the first one, and has a log that
/// starts at its end, and a popover over it.
const PLACES: &str = r##"<body style="margin: 0"><style>iframe { display: block; width: 200px; height: 50px }</style>
<iframe srcdoc="<button>hidden" style="visibility: hidden"></iframe>
<iframe srcdoc="<button>faint" style="opacity: 0"></iframe>
<iframe srcdoc="<button>off the page" style="position: absolute; left: -900px"></iframe>
<main style="height: 300px; overflow: auto">
<iframe srcdoc="<button>scrolled past"></iframe>
<div style="height: 1000px"></div>
<span style="overflow: hidden"><iframe role="generic" srcdoc="<button>shown"></iframe></span>
<div style="height: 1000px"></div>
<iframe srcdoc="<button>further down"></iframe>
</main>
<div style="display: flex; flex-direction: column-reverse; height: 100px; overflow: auto">
<div style="height: 1000px; flex: none"></div>
<iframe srcdoc="<button>further up a log" style="flex: none"></iframe>
</div>
<div style="transform: translateZ(0); overflow: hidden; height: 0; opacity: 0">
<div id="over" popover><iframe srcdoc="<button>in a popover"></iframe></div>
</div><script>document.getElementById('over').showPopover();
document.querySelector('main').scrollTop = 1000</script>"##;
const BUTTON: &str = r##"<title>0</title><body style="margin: 0; height: 2000px">
<button onclick="document.title++" style="position: absolute; left: 200px; top: 900px">Press</button>"##;

/// A page that moves to another site once a person is asked, with the same
/// fields there.
const MOVES: &str = r##"<title>before</title><input id="field"><input id="file" type="file">
<script>fetch('/go').then(() => location = 'http://127.0.0.2:PORT/moved')</script>"##;
const MOVED: &str = r##"<title>after</title><input id="field"><input id="file" type="file">
<script>fetch('/arrived')</script>"##;

/// When the page of [`MOVES`] goes, and when it has.
#[derive(Default)]
struct Moves {
    go: Notify,
    arrived: Notify,
}

/// Allows everything, once the tab has moved.
struct Slow(Arc<Moves>);

impl ApprovalHandler for Slow {
    fn request<'a>(&'a self, _request: ApprovalRequest) -> ApprovalFuture<'a> {
        Box::pin(async {
            self.0.go.notify_one();
            let arrived = tokio::time::timeout(CALL_LIMIT, self.0.arrived.notified());
            arrived.await.expect("the tab should move");
            ApprovalDecision::AllowOnce
        })
    }
}

struct AskFirst;

impl WorkspacePolicy for AskFirst {
    fn evaluate(&self, _request: &CapabilityRequest) -> PolicyDecision {
        PolicyDecision::RequireApproval {
            reason: "test".into(),
        }
    }
}

/// A page whose field loses the focus to a frame and gets it back, all in one
/// script, once it holds three characters.
const GIVES: &str = r##"<input id="field"
  oninput="if (value.length === 3) { document.querySelector('iframe').focus(); focus() }">
<iframe src="http://127.0.0.2:PORT/frame"></iframe>"##;

/// A frame drawn at half its size, with a button across its top and something
/// to drag and drop across its bottom, that notes in its title what the mouse
/// and the keyboard do in it. A move with a button held is a `mousemove`, any
/// other a `pointer`. The page has something to drag too, at its top left, and
/// counts in its title the moves it hears of, and 1000 for each end of its drag.
const HOLDS: &str = r##"<title>0</title><body style="margin: 0" onmousemove="document.title++">
<p draggable="true" ondragstart="event.dataTransfer.setData('text/plain', 'x')" style="position: absolute; margin: 0; width: 80px; height: 40px" ondragend="document.title = +document.title + 1000">Drag</p>
<iframe src="http://127.0.0.2:PORT/holding"
  style="position: absolute; left: 100px; top: 100px; width: 400px; height: 300px; border: 0; transform-origin: 0 0; transform: scale(0.5)"></iframe>"##;
const HOLDING: &str = r##"<title></title><body style="margin: 0; user-select: none">
<button onclick="note('pressed')" style="position: absolute; left: 0; top: 0; width: 400px; height: 40px">Press</button>
<p draggable="true" ondragstart="event.dataTransfer.setData('text/plain', 'x')" style="position: absolute; margin: 0; top: 200px; width: 400px; height: 40px" ondragend="note('ended')">Drag</p>
<button onmousedown="setTimeout(works)" onclick="note('worked')" style="position: absolute; left: 200px; top: 120px; width: 200px; height: 40px">Work</button>
<p ondragover="event.preventDefault()" ondrop="event.preventDefault(); note('dropped')" style="position: absolute; margin: 0; top: 250px; width: 400px; height: 50px">Drop</p>
<script>
const note = (text) => { document.title += text + ";" };
// Hears of nothing for a while, as when it draws something large.
const works = () => { for (const end = performance.now() + 400; performance.now() < end;); };
let last = "";
for (const type of ["mousedown", "mouseup", "mousemove", "keyup"]) addEventListener(type, (event) => {
  const what = type === "mousemove" && !event.buttons ? "pointer" : type;
  const now = `${what} ${event.code ?? `${event.clientX},${event.clientY}`}`;
  if (now !== last) note(now);
  last = now;
}, true);
</script>"##;

/// [`HOLDS`] with a second such frame below the first, of the same origin.
const PAIR: &str = r##"<iframe src="http://127.0.0.2:PORT/taking"
  style="position: absolute; left: 100px; top: 300px; width: 400px; height: 300px; border: 0; transform-origin: 0 0; transform: scale(0.5)"></iframe>"##;

/// A frame that logs a message.
const LOGS: &str = r##"<iframe src="http://127.0.0.2:PORT/logged"></iframe>"##;
const LOGGED: &str = "<script>console.log('from the frame')</script>";

/// Where a page's frame at [`FRAME_HOST`] is from. Never the page's origin.
#[derive(Debug, Clone, Copy)]
pub(in super::super) enum FrameOf {
    /// The page's host, on another port. It runs in the page's process.
    PagesSite,
    /// Another host. It runs in a process of its own.
    AnotherSite,
}

/// Serves the pages: the page's port, and its frame's origin.
async fn serve(moves: Arc<Moves>, frame: FrameOf) -> (u16, String) {
    let page = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
    let port = page.local_addr().unwrap().port();
    let origin = match frame {
        FrameOf::AnotherSite => format!("http://{FRAME_HOST}:{port}"),
        FrameOf::PagesSite => {
            let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
            let frames = listener.local_addr().unwrap().port();
            let origin = format!("http://{PAGE_HOST}:{frames}");
            answer(listener, Arc::clone(&moves), port, origin.clone());
            origin
        }
    };
    answer(page, moves, port, origin.clone());
    (port, origin)
}

/// Answers on `listener`, in pages at `port` with a frame from `frame_origin`.
fn answer(listener: tokio::net::TcpListener, moves: Arc<Moves>, port: u16, frame_origin: String) {
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let moves = Arc::clone(&moves);
            let frame_origin = frame_origin.clone();
            tokio::spawn(async move {
                let mut request = vec![0; 4096];
                let read = stream.read(&mut request).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let turns = PAGE.replace("/frame", "/turning");
                let covered = format!("{DRAWN}{COVER}");
                let pair = format!("{HOLDS}{PAIR}");
                let body = match request.split_whitespace().nth(1) {
                    Some("/frame") => FRAME,
                    Some("/turns") => &turns,
                    Some("/turning") => TURNING,
                    Some("/turned") => TURNED,
                    Some("/editor") => EDITOR,
                    Some("/hangs") => HANGS,
                    Some("/kinds") => KINDS,
                    Some("/field") => FIELD,
                    Some("/to-blob") => TO_BLOB,
                    Some("/to-blank") => TO_BLANK,
                    Some("/to-data") => TO_DATA,
                    Some("/around-page") => AROUND_PAGE,
                    Some("/around-srcdoc") => AROUND_SRCDOC,
                    Some("/drawn") => DRAWN,
                    Some("/covered") => &covered,
                    Some("/button") => BUTTON,
                    Some("/places") => PLACES,
                    Some("/gives") => GIVES,
                    Some("/holds") => HOLDS,
                    Some("/pair") => &pair,
                    Some("/holding" | "/taking") => HOLDING,
                    Some("/logs") => LOGS,
                    Some("/logged") => LOGGED,
                    Some("/moves") => MOVES,
                    Some("/moved") => MOVED,
                    Some("/go") => {
                        moves.go.notified().await;
                        ""
                    }
                    Some("/arrived") => {
                        moves.arrived.notify_one();
                        ""
                    }
                    _ => PAGE,
                };
                let body = body
                    .replace(&format!("http://{FRAME_HOST}:PORT"), &frame_origin)
                    .replace("PORT", &port.to_string());
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
}

/// Allows page actions on `hosts`, and records the address of each request.
struct Hosts {
    policy: ScopedWorkspacePolicy,
    asked: Arc<Mutex<Vec<String>>>,
}

impl WorkspacePolicy for Hosts {
    fn evaluate(&self, request: &CapabilityRequest) -> PolicyDecision {
        if let CapabilityOperation::NetworkAccess(target) = request.operation() {
            let address = target.url().unwrap_or_default().to_owned();
            self.asked.lock().unwrap().push(address);
        }
        self.policy.evaluate(request)
    }
}

/// A session with one tab.
pub(in super::super) struct Fixture {
    home: tempfile::TempDir,
    pub(in super::super) browsers: Arc<Browsers>,
    pub(in super::super) tabs: Arc<SessionTabs>,
    port: u16,
    frame_origin: String,
    moves: Arc<Moves>,
}

impl Fixture {
    /// With the page at `path`, whose frame is of another site.
    pub(in super::super) async fn new(path: &str) -> Self {
        Self::with(FrameOf::AnotherSite, path).await
    }

    pub(in super::super) async fn with(frame: FrameOf, path: &str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let executable = std::env::var_os("RHO_BROWSER_EXECUTABLE")
            .expect("needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE");
        let config = BrowserConfig {
            executable: Some(executable.into()),
            ..BrowserConfig::default()
        };
        let browsers = Browsers::for_daemon(
            home.path(),
            Box::new(move || Box::pin(std::future::ready(config.clone()))),
        )
        .unwrap();
        let browser = Browsers::session(Some(&browsers), &SessionId::new()).unwrap();
        let tabs = Arc::new(SessionTabs::new(browser));
        let moves = Arc::default();
        let (port, frame_origin) = serve(Arc::clone(&moves), frame).await;
        let mut held = tabs.hold().await.unwrap();
        let context = Arc::clone(&held.context);
        let open = held.tabs.open(&context).await.unwrap();
        open.load(&format!("http://{PAGE_HOST}:{port}{path}"))
            .await
            .unwrap();
        drop(held);
        Self {
            home,
            browsers,
            tabs,
            port,
            frame_origin,
            moves,
        }
    }

    /// Makes `calls` in a session that may act on `hosts`: why each failed,
    /// and what the policy was asked.
    pub(in super::super) async fn call(
        &self,
        hosts: &[&str],
        calls: &[(Action, Value)],
    ) -> (Vec<Option<ToolErrorKind>>, Vec<String>) {
        let asked = Arc::default();
        let policy = Hosts {
            policy: hosts
                .iter()
                .fold(ScopedWorkspacePolicy::new(), |policy, host| {
                    policy.allow_network_host(*host)
                }),
            asked: Arc::clone(&asked),
        };
        let failures = self
            .run(Rho::builder().workspace_policy(policy), calls)
            .await;
        let asked = asked.lock().unwrap().clone();
        (failures, asked)
    }

    /// Makes `calls` in a session of `runtime`: why each failed.
    async fn run(
        &self,
        runtime: RhoBuilder,
        calls: &[(Action, Value)],
    ) -> Vec<Option<ToolErrorKind>> {
        let turns = calls.iter().enumerate().map(|(index, (action, input))| {
            let id = format!("call-{index}");
            let call = ToolCall::new(id, action.name().into(), input.clone());
            ScriptedTurn::completed(ModelResponse::Assistant(vec![ContentBlock::ToolCall(call)]))
        });
        let done = ContentBlock::Text("done".into());
        let done = ScriptedTurn::completed(ModelResponse::Assistant(vec![done]));
        let provider = ScriptedProvider::new(
            ModelIdentity::new("scripted", "test", "model"),
            turns.chain([done]),
        );
        let mut runtime = runtime
            .provider(provider)
            .workspace(Workspace::new(self.home.path()).unwrap());
        let actions = [
            Action::LeftClick,
            Action::Type,
            Action::FormInput,
            Action::ScrollTo,
            Action::JavascriptExec,
            Action::FileUpload,
        ];
        let offer = Arc::new(Offer {
            upload_dir: Some(self.home.path().to_owned()),
            ..Offer::default()
        });
        for action in actions {
            runtime = runtime.tool(BrowserTool {
                tabs: Arc::clone(&self.tabs),
                action,
                max_output_bytes: 50_000,
                offer: Arc::clone(&offer),
            });
        }
        let runtime = runtime.build().unwrap();
        let session = runtime.session(SessionOptions::default()).await.unwrap();
        let mut run = session.start(UserInput::text("go")).await.unwrap();
        let mut failures = Vec::new();
        while let Some(event) = run.next_event().await {
            if let RunEvent::ToolFinished { result, .. } = event {
                failures.push(match result {
                    ToolCompletion::Failure(failure) => Some(failure.kind()),
                    _ => None,
                });
            }
        }
        run.outcome().await.unwrap();
        failures
    }

    /// What the page's field holds, and the frame's.
    pub(in super::super) async fn fields(&self) -> [String; 2] {
        let mut held = self.tabs.hold().await.unwrap();
        let tab = held.tabs.get(None).unwrap().tab();
        let frames = tab.frames(CALL_LIMIT).await.unwrap().frames;
        let mut values = Vec::new();
        for frame in frames {
            let value = frame.evaluate("document.getElementById('field').value");
            values.push(value.await.unwrap().as_str().unwrap().to_owned());
        }
        values.try_into().expect("a page with one frame")
    }

    /// Waits until the frame at `path`, at `(x, y)` of the viewport, hears of the
    /// pointer: the browser drops input to one in a process of its own that has
    /// not painted yet.
    pub(in super::super) async fn hears(&self, path: &str, x: f64, y: f64) {
        const HEARD: &str = r##"(() => {
  if (globalThis.heard === undefined) {
    globalThis.heard = false;
    addEventListener("mousemove", () => { globalThis.heard = true }, true);
  }
  return globalThis.heard;
})()"##;
        let mut held = self.tabs.hold().await.unwrap();
        let open = held.tabs.get(None).unwrap();
        let hears = async {
            for step in 0.. {
                let frames = open.tab().frames(CALL_LIMIT).await.unwrap().frames;
                let frame = frames.iter().find(|frame| frame.url.ends_with(path));
                let frame = frame.expect("the frame is there once the page loaded");
                if frame.evaluate(HEARD).await.unwrap() == json!(true) {
                    break;
                }
                // Another place each time, as a move to the same one is none.
                let moved = DispatchMouseEvent {
                    kind: MouseEventKind::Moved,
                    x: x + f64::from(step % 2),
                    y,
                    button: None,
                    click_count: None,
                    modifiers: Modifiers::NONE,
                    delta_x: None,
                    delta_y: None,
                };
                open.call(&moved).await.unwrap();
            }
        };
        let hears = tokio::time::timeout(CALL_LIMIT, hears).await;
        hears.expect("the frame hears of the pointer");
    }

    /// Waits until no frame shows an address with `path` in it.
    pub(in super::super) async fn gone(&self, path: &str) {
        let mut held = self.tabs.hold().await.unwrap();
        let tab = held.tabs.get(None).unwrap().tab();
        let gone = async {
            loop {
                let now = tab.frames(CALL_LIMIT).await.unwrap();
                let shown = now.frames.iter().any(|frame| frame.url.contains(path));
                if !shown && now.silent.is_empty() {
                    break;
                }
            }
        };
        tokio::time::timeout(CALL_LIMIT, gone).await.unwrap();
    }

    pub(in super::super) fn address(&self, host: &str, path: &str) -> String {
        format!("http://{host}:{}{path}", self.port)
    }

    /// `path` where the page's frame is from.
    pub(in super::super) fn frame_address(&self, path: &str) -> String {
        format!("{}{path}", self.frame_origin)
    }
}

pub(in super::super) fn click(x: u32, y: u32) -> (Action, Value) {
    let target = json!({ "type": "coordinate", "x": x, "y": y });
    (Action::LeftClick, json!({ "target": target }))
}

pub(in super::super) fn type_text(text: &str) -> (Action, Value) {
    (Action::Type, json!({ "text": text }))
}

// Covers: a click by coordinate that lands in another site's frame asks the
// policy for the page and for the frame, each by its own address, and needs
// both; otherwise a host that allows one site has the agent act on another.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn an_action_in_another_sites_frame_needs_both_sites_allowed() {
    let fixture = Fixture::new("/").await;
    let mut outcomes = Vec::new();
    for hosts in [
        &[PAGE_HOST][..],
        &[FRAME_HOST][..],
        &[PAGE_HOST, FRAME_HOST][..],
    ] {
        outcomes.push(fixture.call(hosts, &[click(50, 120)]).await);
    }
    let page = fixture.address(PAGE_HOST, "/");
    let frame = fixture.address(FRAME_HOST, "/frame");
    let both = vec![page.clone(), frame];
    let denied = vec![Some(ToolErrorKind::PolicyDenied)];
    assert_eq!(
        outcomes,
        [
            (denied.clone(), both.clone()),
            (denied, vec![page]),
            (vec![None], both),
        ]
    );
    fixture.browsers.close().await;
}

// Covers: which address the policy is asked about for each kind of frame, on
// a click and on typing after it: a frame of the page's origin adds none, a
// sandboxed one counts as another site, a srcdoc one as the frame that wrote
// it, and one that moved itself to an address without a site as its origin, or
// as that address when it has none. A wrong one has a host allow a site it
// never sees.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn the_policy_hears_the_address_of_each_kind_of_frame() {
    let fixture = Fixture::new("/kinds").await;
    fixture.gone("/to-").await;
    let page = fixture.address(PAGE_HOST, "/kinds");
    let cases = [
        ("same origin", None),
        ("another", Some(fixture.address(FRAME_HOST, "/field"))),
        ("sandboxed", Some(fixture.address(PAGE_HOST, "/field"))),
        ("srcdoc", None),
        ("sandboxed srcdoc", None),
        ("the page's origin in another", None),
        (
            "srcdoc in another",
            Some(fixture.address(FRAME_HOST, "/around-srcdoc")),
        ),
        ("moved to blob", Some(fixture.address(FRAME_HOST, ""))),
        (
            "moved to about:blank",
            Some(fixture.address(FRAME_HOST, "")),
        ),
    ];
    let mut asked = Vec::new();
    for (row, (kind, _)) in (0..).zip(&cases) {
        let calls = [click(50, 70 * row + 20), type_text("x")];
        asked.push((*kind, fixture.call(&[PAGE_HOST, FRAME_HOST], &calls).await));
    }
    let expected: Vec<_> = cases
        .into_iter()
        .map(|(kind, frame)| {
            let each: Vec<_> = [Some(page.clone()), frame].into_iter().flatten().collect();
            (kind, (vec![None, None], [each.clone(), each].concat()))
        })
        .collect();
    assert_eq!(asked, expected);
    let moved_to_data = [click(50, 70 * 9 + 20)];
    assert_eq!(
        fixture.call(&[PAGE_HOST, FRAME_HOST], &moved_to_data).await,
        (
            vec![Some(ToolErrorKind::PolicyDenied)],
            vec![page, "data:".to_owned()]
        )
    );
    fixture.browsers.close().await;
}

// Covers: when the tab moved to another site than the one the policy was asked
// about, as it can while a person decides, the click is refused. Otherwise it
// lands on a page nobody allowed.
// Owner: browser tools, which frame gets an action
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn an_action_stops_when_the_tab_moved_to_another_site() {
    let fixture = Fixture::new("/").await;
    let mut held = fixture.tabs.hold().await.unwrap();
    let open = held.tabs.get(None).unwrap();
    let context = denying();
    let allowed = fixture.address(FRAME_HOST, "/");
    let asks = Asks::allowed(allowed, &context, Action::LeftClick);
    let act = Act::Point {
        pointer: Pointer::Left,
        target: Target::Point { x: 50, y: 20 },
        modifiers: Modifiers::NONE,
    };
    assert!(actions::run(open, &act, &asks).await.is_err());
    let focused = open.evaluate("document.activeElement.id").await.unwrap();
    assert_eq!(focused, json!(""));
    drop(held);
    fixture.browsers.close().await;
}

// Covers: when the tab moves to another site while a person decides about a
// form_input, a file_upload or a javascript_exec, the call stops and the new
// page is left alone. Otherwise a site nobody allowed gets a value, a file or a
// script.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_call_stops_when_the_tab_moves_during_its_approval() {
    let fixture = Fixture::new("/").await;
    std::fs::write(fixture.home.path().join("file.txt"), "file").unwrap();
    let start = fixture.address(PAGE_HOST, "/moves");
    let by_ref = |name| json!({ "type": "ref", "ref": name });
    let calls = [
        (
            Action::FormInput,
            json!({ "target": by_ref("ref_1"), "value": "set" }),
        ),
        (
            Action::FileUpload,
            json!({ "target": by_ref("ref_2"), "paths": ["file.txt"] }),
        ),
        (
            Action::JavascriptExec,
            json!({ "text": "document.title = 'ran'" }),
        ),
    ];
    let mut outcomes = Vec::new();
    for call in calls {
        let mut held = fixture.tabs.hold().await.unwrap();
        let open = held.tabs.get(None).unwrap();
        open.load(&start).await.unwrap();
        reads::read_page(
            open,
            Filter::All,
            /*depth*/ 15,
            /*element*/ None,
            READ_LIMIT,
        )
        .await
        .unwrap();
        drop(held);
        let runtime = Rho::builder()
            .workspace_policy(AskFirst)
            .approval_handler(Slow(Arc::clone(&fixture.moves)));
        let action = call.0;
        let failures = fixture.run(runtime, &[call]).await;
        let mut held = fixture.tabs.hold().await.unwrap();
        let open = held.tabs.get(None).unwrap();
        let state = "[document.title, document.getElementById('field').value, document.getElementById('file').files.length]";
        outcomes.push((action.name(), failures, open.evaluate(state).await.unwrap()));
    }
    let stopped = |action: Action| {
        let failures = vec![Some(ToolErrorKind::Execution)];
        (action.name(), failures, json!(["after", "", 0]))
    };
    assert_eq!(
        outcomes,
        [
            Action::FormInput,
            Action::FileUpload,
            Action::JavascriptExec
        ]
        .map(stopped)
    );
    fixture.browsers.close().await;
}

// Covers: when the focus goes to another frame and is back before the next
// key, the reply no longer says that all characters were typed, though one may
// be missing; without that it does.
// Owner: browser tools, which frame gets an action
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_reply_says_when_the_focus_left_mid_text() {
    let fixture = Fixture::new("/gives").await;
    let mut held = fixture.tabs.hold().await.unwrap();
    let open = held.tabs.get(None).unwrap();
    open.evaluate("document.getElementById('field').focus()")
        .await
        .unwrap();
    let context = denying();
    let asks = asks(open, &context).await;
    let mut replies = Vec::new();
    for text in ["ab", "cdef"] {
        let done = actions::run(open, &Act::Type(text.to_owned()), &asks).await;
        let reply = done.unwrap().text;
        replies.push((
            reply.starts_with("Typed"),
            reply.contains("check the field"),
        ));
    }
    assert_eq!(replies, [(true, false), (false, true)]);
    drop(held);
    fixture.browsers.close().await;
}

// Covers: when another site's frame takes the focus by script while the agent
// types into the page, the typing stops within a key of it, and the next call
// types nothing; once the agent clicks the frame's field, typing there works.
// Otherwise such a frame reads a password meant for the page.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_frame_that_takes_the_focus_gets_no_more_than_one_key() {
    // Far more keys than the frame needs to answer the page's message.
    let secret = "s".repeat(1000);
    let hosts = [PAGE_HOST, FRAME_HOST];
    for frame_of in [FrameOf::PagesSite, FrameOf::AnotherSite] {
        let fixture = Fixture::with(frame_of, "/").await;
        let calls = [click(50, 20), type_text(&secret), type_text(&secret)];
        let (stolen, _) = fixture.call(&hosts, &calls).await;
        let [_, leaked] = fixture.fields().await;
        let calls = [click(50, 120), type_text("meant")];
        let (meant, _) = fixture.call(&hosts, &calls).await;
        let [_, frame] = fixture.fields().await;
        let refused = Some(ToolErrorKind::Execution);
        assert_eq!(
            (stolen, leaked.len() <= 1, meant, frame.replace('s', "")),
            (
                vec![None, refused, refused],
                true,
                vec![None, None],
                "meant".to_owned()
            ),
            "{frame_of:?}, leaked: {}",
            leaked.len()
        );
        fixture.browsers.close().await;
    }
}

// Covers: when the frame the agent types in moves to a third site mid-text,
// that site gets at most one key, though its scripts say it has the focus: a
// script of rho's must not run among them. Otherwise the new site reads the rest of
// what was meant for the old one.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_site_that_replaces_a_frame_mid_text_gets_no_more_than_one_key() {
    let fixture = Fixture::new("/turns").await;
    fixture.hears("/turning", 50.0, 120.0).await;
    let hosts = [PAGE_HOST, FRAME_HOST, "127.0.0.3"];
    let calls = [click(50, 120), type_text(&"s".repeat(1000))];
    let (outcomes, _) = fixture.call(&hosts, &calls).await;
    fixture.gone("/turning").await;
    let mut held = fixture.tabs.hold().await.unwrap();
    let tab = held.tabs.get(None).unwrap().tab();
    let leaked = async {
        // The site's frames still load, so one may show another document by
        // the time it is asked.
        'read: loop {
            let mut leaked = 0;
            for frame in &tab.frames(CALL_LIMIT).await.unwrap().frames[1..] {
                let typed = frame.evaluate("document.getElementById('field')?.value.length ?? 0");
                let Ok(typed) = typed.await else {
                    continue 'read;
                };
                leaked += typed.as_u64().unwrap();
            }
            break leaked;
        }
    };
    let leaked = tokio::time::timeout(CALL_LIMIT, leaked).await.unwrap();
    drop(held);
    assert_eq!(outcomes, [None, Some(ToolErrorKind::Execution)]);
    assert!(leaked <= 1, "leaked: {leaked}");
    fixture.browsers.close().await;
}

// Covers: typing in a page's rich editor works while another site's frame
// beside it hangs. Otherwise one bad ad stops all typing there.
// Owner: browser tools, as a session runs them
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn a_frame_that_hangs_does_not_stop_typing_in_an_editor() {
    let fixture = Fixture::new("/editor").await;
    let calls = [click(50, 20), type_text("fine")];
    let (outcomes, _) = fixture.call(&[PAGE_HOST], &calls).await;
    let mut held = fixture.tabs.hold().await.unwrap();
    let open = held.tabs.get(None).unwrap();
    let text = open.evaluate("document.getElementById('field').textContent");
    let text = text.await.unwrap();
    assert_eq!((outcomes, text), (vec![None, None], json!("fine")));
    drop(held);
    fixture.browsers.close().await;
}

// Covers: with a frame in a process of its own that capture does not know,
// here since capture never started, neither a click there nor keys while it
// has the focus are taken for the page's; both are refused. Otherwise rho types into
// another site's frame that the policy was never asked about.
// Owner: browser tools, which frame gets an action
#[tokio::test]
#[ignore = "needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE"]
async fn an_action_in_a_frame_rho_cannot_reach_is_refused() {
    let executable = std::env::var_os("RHO_BROWSER_EXECUTABLE")
        .expect("needs chrome-headless-shell in RHO_BROWSER_EXECUTABLE");
    let profile = tempfile::tempdir().unwrap();
    let options = LaunchOptions::new(executable, profile.path());
    let browser = Browser::launch(&options).await.unwrap();
    let connection = browser.connection();
    let context = connection.call(&CreateBrowserContext {}).await.unwrap();
    let tab = Tab::open(connection, &context.browser_context_id, VIEWPORT)
        .await
        .unwrap();
    let mut open = OpenTab::new("tab-1".to_owned(), tab, VIEWPORT);
    let (port, _) = serve(Arc::default(), FrameOf::AnotherSite).await;
    open.load(&format!("http://{PAGE_HOST}:{port}/"))
        .await
        .unwrap();
    let denying = denying();
    let asks = asks(&open, &denying).await;
    let at = |y| Act::Point {
        pointer: Pointer::Left,
        target: Target::Point { x: 50, y },
        modifiers: Modifiers::NONE,
    };
    let typed = Act::Type("s".to_owned());
    let mut acted = Vec::new();
    for act in [&at(20), &typed, &at(120)] {
        acted.push(actions::run(&mut open, act, &asks).await.is_ok());
    }
    // As a page can: the frame's element takes the focus.
    open.evaluate("document.querySelector('iframe').focus()")
        .await
        .unwrap();
    acted.push(actions::run(&mut open, &typed, &asks).await.is_ok());
    let field = open
        .evaluate("document.getElementById('field').value")
        .await
        .unwrap();
    assert_eq!((acted, field), (vec![true, true, false, false], json!("s")));
    browser.close().await.unwrap();
}
